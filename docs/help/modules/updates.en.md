# About, updates, and feedback

## Open and use

Open **Settings → About & updates**. Copy the Janus version, commit, and running platform shown at the top. Expand **Core components** for the dependency versions in this build. Click the entire **Updates** or **Feedback** row to expand that section. **Open help** opens the offline manual without needing a network connection. **Privacy policy** opens the complete scrollable policy inside the app, without opening a browser.

![About, updates, and feedback screen](../images/updates.jpg)

*About and updates: view the current version and available update entry, and open help or feedback.*

![In-app privacy policy](../images/privacy.jpg)

*Read the privacy policy in the app and review logs or feedback attachments before sharing.*

## Things to know

**The GitHub build checks for updates and opens a verified release page. It does not download or run an installer.** A build with the pinned release public key first verifies the platform’s Minisign manifest, then compares GitHub’s published package digests. An absent or invalid signature or a digest mismatch blocks the update link. The Microsoft Store manages updates for its package. The check needs no GitHub credentials and does not upload device traffic or logs.

## Check for an update and choose a package

1. Choose a channel. **Stable** only considers stable releases; **RC** also considers release candidates; **Nightly** also considers nightly releases. Comparison uses version numbers, not upload timestamps or commit dates. Stay on Stable for everyday use unless testing a prerelease.
2. Select **Check for updates**. If an update is available, select **View release** and confirm it belongs to the intended Janus repository. **No releases in this channel** is not **You're up to date**. If the check fails, check network access and the selected channel.
3. **Automatically check** is off by default. When enabled, Janus checks about once an hour while running. It saves the channel and switch separately, without saving drafts in other sections.
4. For an upgrade, read the release notes, then match the OS, CPU, and installation method. For example, v0.2.0 offers ZIP/EXE/MSI for Windows x64, ZIP/PKG/DMG for Apple Silicon macOS, and TAR.GZ/DEB/AppImage targeting Ubuntu 24.04 x64. Portable archives and installers work differently. Back up preferences and important recordings rather than treating the recording folder as replaceable application files.
5. For a manual download, verify the platform’s `SHA256SUMS.minisig` with the trusted Janus public key. Then compare the downloaded file’s SHA-256 with its exact filename entry in the verified manifest. Stop if either check fails. Historical unsigned releases do not offer this protection; Minisign does not grant OS trust.

## Report a problem or suggest a feature

1. Describe what you did, what you expected, and what happened. Copy the version and platform. For a transport- or layout-specific issue, include its category, relevant settings, and reproducible steps rather than an entire capture.
2. In **Feedback**, refresh the local diagnostics and adjust **Include recent logs** and **Hide file and folder names** as needed. Review the preview before copying or saving it as TXT. The log-folder action can help locate the relevant time range. Even with file names hidden, remove credentials, device identifiers, addresses, topics, and personal paths before sharing.
3. The GitHub bug and feature buttons open blank issue forms of the selected type; they do not attach the report or submit it. Paste only the material you have reviewed. You can also copy the feedback email address and send a message yourself. Do not attach raw device traffic to a public issue.

**Install location:** Windows Setup/MSI offer a separate writable destination for first installation and keep the registered destination on upgrade. Do not relocate during upgrades. Place macOS DMG/ZIP apps in a suitable folder; the PKG defaults to Applications with native destination customization. Linux DEB uses standard system paths; choose AppImage or TAR.GZ for arbitrary folders.
