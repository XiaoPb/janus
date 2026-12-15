# Janus desktop packages

In GitHub Actions, open **Desktop checks**, choose **Run workflow**, and enable
**Build portable and installer artifacts after tests**. Pushing a version tag
matching the workspace version (e.g. v0.1.0) runs the same packaging jobs.
Branch pushes and pull requests only run tests. All three platform tests must
pass before packaging starts. The workflow only uploads Actions artifacts; it
does not push commits or create a GitHub Release. Hosted runners do not
currently have a provisioned signing identity. Windows version-tag packaging
fails closed until a release signer is configured; manual builds on a fresh
hosted runner produce unsigned Windows artifacts.

| Runner | Portable | Installer |
| --- | --- | --- |
| windows-latest (x86_64) | ZIP with Janus/janus-ui.exe | NSIS per-user setup.exe |
| macos-15 (Apple Silicon) | ZIP containing Janus.app | PKG installing to /Applications |
| ubuntu-24.04 (x86_64) | tar.gz with Janus/janus-ui | Debian package with desktop entry |

Each Actions artifact contains both formats plus SHA256SUMS. After extracting the
Actions wrapper, verify with sha256sum -c *-SHA256SUMS (macOS: shasum -a 256 -c)
or compare Get-FileHash -Algorithm SHA256 on Windows. Hashes detect corruption,
not publisher identity. PKG installers are unsigned; macOS .app uses ad hoc
signing only, not Developer ID or notarization. No auto-install authorization.

## Local reproduction

Use the host platform's pinned rustup toolchain, Python 3.11+ and native tools
(NSIS 3 makensis on PATH; macOS command-line tools; or Ubuntu desktop libraries
and dpkg-dev as listed in .github/workflows/desktop.yml). From the repository root:

    cargo build --locked --release -p janus-ui --bin janus-ui
    python packaging/build.py

Outputs: target/packages. Only the executable, bundle metadata, icons and license
files are packaged, never the entire build directory. Portable means unpack and
run, not a fully static build: Linux needs compatible desktop libraries, a working
graphics driver and Bluetooth stack for BLE. On installed builds use a writable
user storage location, not /usr/bin or the signed macOS app bundle.

NSIS updates only the application executable, licenses, shortcut and uninstall
metadata. Close Janus before upgrading. Uninstall uses explicit filenames and
removes the program directory only when empty; recordings, logs and preferences
remain. The Linux and macOS packages contain no cleanup scripts.

## Optional Lua worker

Manual Actions builds can enable **Include the optional Lua automation worker**
together with **Build portable and installer artifacts**. The default and tag
packages exclude the worker even when an old binary exists in target/release.
For local packaging, build the UI as above, then run:

    cargo build --locked --release -p janus-automation-lua --features worker --bin janus-automation-lua

Set `JANUS_WITH_LUA=true` for `python packaging/build.py`. The packager rejects
missing or empty binaries. It stages the worker beside the UI: Janus/ in the
portable Windows and Linux archives, the Windows install directory, /usr/bin
in the DEB, and Janus.app/Contents/MacOS in the macOS ZIP and PKG. The worker
receives the same Windows signing policy as the UI; macOS signs the helper
before signing the bundle. Extract portable builds into a fresh directory so
a previously extracted worker cannot persist. Packaging does not run scripts
or grant a device capability. Test staging with `python packaging/test_build.py`.

## Windows Authenticode

For a **local development build**, with a dedicated development code-signing
certificate in the current Windows user's Personal store:

    pwsh -NoProfile -File scripts/build-windows-signed.ps1 -Thumbprint <thumbprint>

The wrapper signs the standard output, `target/release/janus-ui.exe`, after
Cargo succeeds. Plain `cargo build` does not sign and can replace that file.
Close any running Janus instance before rebuilding. The development signer
must be the self-signed `CN=Janus Local Development`. Keep the private key
non-exportable and out of Git and CI. Development signing does not change trust
stores and does not remove SmartScreen warnings.

To locally exercise signed packaging, set `JANUS_WINDOWS_SIGNING=development`
and `JANUS_WINDOWS_SIGNING_THUMBPRINT` to the development certificate thumbprint
before running `python packaging/build.py`. The portable ZIP contains the signed
EXE; the NSIS setup EXE is signed after assembly. Development signatures are not
for distribution. With no signing mode configured, the packager adds no
signatures.

For a **Windows release**, first provision an externally issued code-signing
certificate with its signing key accessible to the Windows build account in
`Cert:\CurrentUser\My` (for example through a supported hardware key provider).
On that signing host set `JANUS_WINDOWS_SIGNING=release`,
`JANUS_WINDOWS_SIGNING_THUMBPRINT`, and `JANUS_WINDOWS_TIMESTAMP_URL` to the
HTTPS URL supplied by the timestamp authority. The packager aborts if the
signer is missing, untrusted, self-signed, expired, or either executable lacks a
verifiable timestamped signature. Signed files are hashed after signing. Windows
version-tag builds enforce the same policy and cannot use development mode.
Hosted release runs need the real signing identity provisioned before pushing
a version tag; a thumbprint alone cannot provision a private key. The generated
NSIS uninstaller is not signed separately.

## Acceptance before distribution

Verify the native archive and installer separately on clean machines. Launch,
check the icon/version, save a preference and recording, upgrade and uninstall,
and confirm the user data survived. Confirm OS signing/notarization expectations
before any public release. CI checks archive structure and installer generation;
those checks do not exercise an actual installation.
