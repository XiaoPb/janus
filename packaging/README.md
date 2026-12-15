# Janus desktop packages

In GitHub Actions, open **Desktop checks**, choose **Run workflow**, and enable
**Build portable and installer artifacts after tests**. Pushing a version tag
matching the workspace version (e.g. v0.1.0) runs the same packaging jobs.
Branch pushes and pull requests only run tests. All three platform tests must
pass before packaging starts. The workflow only uploads Actions artifacts; it
does not push commits, create a GitHub Release, or access signing keys.

| Runner | Portable | Installer |
| --- | --- | --- |
| windows-latest (x86_64) | ZIP with Janus/janus-ui.exe | NSIS per-user setup.exe |
| macos-15 (Apple Silicon) | ZIP containing Janus.app | PKG installing to /Applications |
| ubuntu-24.04 (x86_64) | tar.gz with Janus/janus-ui | Debian package with desktop entry |

Each Actions artifact contains both formats plus SHA256SUMS. After extracting the
Actions wrapper, verify with sha256sum -c *-SHA256SUMS (macOS: shasum -a 256 -c)
or compare Get-FileHash -Algorithm SHA256 on Windows. Hashes detect corruption,
not publisher identity. Windows and PKG installers are unsigned; macOS .app uses
ad hoc signing only, not Developer ID or notarization. No auto-install authorization.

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

## Acceptance before distribution

Verify the native archive and installer separately on clean machines. Launch,
check the icon/version, save a preference and recording, upgrade and uninstall,
and confirm the user data survived. Confirm OS signing/notarization expectations
before any public release. CI checks archive structure and installer generation;
those checks do not exercise an actual installation.
