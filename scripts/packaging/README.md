# Janus desktop packages

In GitHub Actions, open **Desktop checks**, choose a branch and **Run workflow**,
then enable **Build portable and installer artifacts after tests**. Branch pushes
and pull requests only run tests. Manual branch builds can upload Actions
artifacts, but never publish a Release. A push of a tag matching the workspace
version (for example `v0.1.0`) runs the publishing pipeline described below.
Each platform uses one hosted matrix job for tests and, only for an explicit
manual package build or version-tag push, its three release package formats.
The Ubuntu preparation job generates the shared locked license catalog and
validates/snapshots tag policy. The Windows runner tests real installer
lifecycles before Rust tests, then reuses that runner for release packaging.
All three matrix jobs (including packaging when requested) normally must
succeed before signing or publishing. The official zero-step Mac capacity
exception below does not apply to branch or manual preflights. Automatic branch/PR checks never package; newer
automatic runs may cancel stale checks of the same event/ref, never tag or
manual builds.

### Publish a version tag

Only the exact historical tags `v0.1.0` and `v0.2.0` remain exceptions
for unsigned GitHub releases. Starting with `v0.3.0`, all other tag pushes, including release
candidates, require Minisign signatures for every eligible platform manifest.
Branch pushes, pull requests, source builds, and the Store pipeline do not
receive the private key.

1. Set the workspace version and write the public highlights in
   `docs/releases/v<version>.md`. Merge the reviewed commit to `master`.
   Protect that branch and restrict creation of release tags to maintainers.
2. Pin the **bare Ed25519 Minisign public key** (the second line of a
   Minisign public-key file) in the repository Actions variable
   `JANUS_UPDATE_MINISIGN_PUBLIC_KEY`. This public value is snapshotted by
   preflight and injected into each official GitHub build. It is not a secret.
3. In the `release-minisign` Actions environment, permit version tags only
   and require a maintainer's approval. Store the encrypted Minisign **private
   key file contents** in the environment secret `JANUS_MINISIGN_SECRET_KEY`
   and its passphrase in the environment secret `JANUS_MINISIGN_PASSWORD`.
   Do not add either as a repository-level secret, variable, workflow
   parameter, committed file, log, or artifact. Keep a protected offline
   backup separately. Review the tag SHA and exact signing workflow before
   approving; repository or environment administrators can alter policies.
4. Push the intended tag. CI requires the tagged commit to be on
   `origin/master` and the independent platform eligibility gate to pass. Hosted
   builders package with the public key only. The protected signer runs on a
   separate runner, validates all package hashes, signs the exact eligible
   SHA256SUMS files, and
   uploads just their `.minisig` files. The publisher independently checks
   the signatures and every expected package and digest before creating a
   draft. It verifies GitHub's uploaded asset sizes and digests and the tag
   again before publishing. A prerelease version suffix marks the Release
   as a prerelease.
5. On failure, no incomplete Release is made public. Re-run **failed jobs** on
   the same workflow run: successful platform artifacts from earlier attempts
   remain valid. Artifacts are scoped by the run ID, exact event SHA and runner
   OS/architecture; each producer records its checked-out commit, workspace
   version/tag, platform, Lua flag, attempt and SHA-256 of its checksum manifest
   in an internal provenance file. The signer and publisher reject mismatched
   run, commit, version, platform, missing/extra files or invalid actual hashes.
   A rerun may replace only its own same-run platform artifact. The signature
   artifact is scoped to that same run/SHA, and its signatures must verify the
   current actual manifests. Provenance is internal to Actions and is not a
   public Release asset. A retry only resumes its own unchanged draft and
   only reuses fully verified assets. The workflow does not replace existing
   public Releases or overwrite draft assets.
6. Do not rotate the public variable as a routine step: existing clients pin
   the old key. Coordinate a verified trust migration (or an explicit manual
   update if the old key is compromised) before changing it.

Minisign proves publishing authenticity to the Janus updater, not OS-level
trust. Hosted Windows GitHub packages have no Authenticode signature under
this scheme. macOS uses an ad hoc app signature; the installers are not
Developer ID-signed or notarized. Microsoft Store MSIX remains separate and
does not use Janus's GitHub update channel.


| Platform | Portable | Installation |
| --- | --- | --- |
| Windows x64 | ZIP | Per-user NSIS Setup EXE; per-user MSI (separate install directory) |
| macOS Apple Silicon | ZIP containing Janus.app | PKG or DMG (drag Janus.app to Applications) |
| Ubuntu 24.04 x64 | tar.gz or AppImage | DEB with desktop entry |

Each platform packages one release executable into three formats and publishes
one SHA256SUMS file. The in-app updater keeps its existing canonical asset names;
MSI, DMG and AppImage are alternate GitHub downloads. AppImage uses the same
Ubuntu 24.04 build as the tarball and needs compatible host desktop libraries;
it is not a promise of compatibility with older or arbitrary Linux distributions.
MSI and NSIS are alternative installations, not in-place upgrades of each other. Windows packages carry a channel marker: portable ZIP, NSIS Setup and MSI update only their own recognized installation. About downloads the selected package against its signed platform manifest, repeats verification in an independent helper, waits for a deliberate restart, and does not touch user-edited Lua scripts. The helper uses Setup's silent mode or the native per-user MSI service, never upgrades an MSI through Setup, and does not automatically reboot Windows. A release link is still available for manual installation, unsupported placements and other platforms.

For manual verification, obtain the [Janus release public key](../../docs/upgrade/release-signatures.md)
from a trusted source independently of the package download. In the directory containing the
package, its platform manifest, and the manifest's signature:

    minisign -Vm janus-<version>-<platform>-SHA256SUMS -P <trusted-public-key>
    sha256sum -c janus-<version>-<platform>-SHA256SUMS

Use `shasum -a 256 -c` on macOS or compare the selected package's
`Get-FileHash -Algorithm SHA256` with its exact row on Windows. If you downloaded
only one package, compare just its own row rather than requiring every format.
Verify the signature **before** trusting any hash in the manifest. A SHA-256
match alone detects corruption, not publisher identity.

## Local reproduction

Use the host platform's pinned rustup toolchain, Python 3.11+ and native tools
(NSIS 3 makensis on PATH; macOS command-line tools; or Ubuntu desktop libraries
and dpkg-dev as listed in .github/workflows/desktop.yml).
Local builds default to the base pair. Set `JANUS_EXPANDED_PACKAGES=true` to
produce the same three formats per platform as CI; Windows also needs WiX 3.14,
and Linux needs the pinned, SHA-256-verified appimagetool and runtime from the
workflow exposed through `JANUS_APPIMAGETOOL` and `JANUS_APPIMAGE_RUNTIME`.
From the repository root:

    cargo build --locked --release -p janus-ui --bin janus-ui
    python scripts/packaging/build.py

Outputs: target/packages. Only public executables, bundle metadata, icons, licenses
and the explicit set of Lua source examples are packaged, never the entire build directory. Portable means unpack and
run, not a fully static build: Linux needs compatible desktop libraries, a working
graphics driver and Bluetooth stack for BLE. On installed builds use a writable
user storage location, not /usr/bin or the signed macOS app bundle.

### Installation destinations

- Windows Setup EXE: select a dedicated writable folder on the Directory page; default is `%LOCALAPPDATA%\Programs\Janus`. Existing installations retain the registered directory. For unattended first-time setup, `/S /D=C:\My Janus` must end with the unquoted `/D=` path, including spaces.
- Windows MSI: standard Windows Installer directory dialog; default is `%LOCALAPPDATA%\Janus MSI`. The package remains per-user, not elevated. For unattended installation from Command Prompt, `msiexec /i Janus.msi /quiet /norestart JANUSFOLDER="C:\My Janus MSI"` (quote the value only). Upgrades preserve the previous installation directory; do not specify a different folder for an installed product.
- Choose a dedicated empty folder for a new Setup or MSI installation, separate from any portable ZIP or other Janus installation. Never install MSI over a portable copy. Custom installed paths remain eligible for the corresponding verified updater only if registration matches the running executable. Unknown or moved installations retain manual updates.
- macOS PKG: the Distribution custom location defaults to `/Applications`; native Installer customization exposes the destination. DMG and ZIP let you place `Janus.app` into any suitable writable app folder. Close Janus before installing or replacing it. macOS automatic upgrade remains manual.
- Linux DEB: system package manager tracks the standard `/usr/bin` and `/usr/share` paths; not relocatable. To choose any writable directory use AppImage (mark executable) or extract TAR.GZ. Linux automatic upgrade remains manual.

NSIS updates only application executables, licenses, the shipped source examples,
shortcut and uninstall metadata. Close Janus before upgrading. Existing Lua sources are not overwritten.
Uninstall leaves all scripts intact and removes the program directory only when
empty; recordings, logs and preferences remain. The Linux and macOS packages
contain no cleanup scripts.

## Lua worker

Official version-tag packages include the Lua worker on all three platforms.
Manual Actions builds can enable **Include the Lua automation worker** together
with **Build portable and installer artifacts**; manual core-only builds exclude
it even if an old binary exists in target/release. The workflow uses the same
flag for test-time license disclosure and packaging; every worker-enabled
package must contain the real worker executable. For local packaging, set
`JANUS_WITH_LUA=true` before building the UI to embed the matching third-party
license inventory, then run:

    cargo build --locked --release -p janus-automation-lua --features worker --bin janus-automation-lua

Set `JANUS_WITH_LUA=true` for `python scripts/packaging/build.py`. The packager rejects
missing or empty binaries. It stages the worker beside the UI: Janus/ in the
portable Windows and Linux archives, the Windows install directory, /usr/bin
in the DEB, and Janus.app/Contents/MacOS in the macOS ZIP and PKG. The worker
receives the same Windows signing policy as the UI; macOS signs the helper
before signing the bundle. Extract portable builds into a fresh directory so
a previously extracted worker cannot persist. Packaging does not run scripts
or grant a device capability. Test staging with `python scripts/packaging/test_build.py`.

### Curated Lua source examples

Both normal and Lua-enabled packages include the same seven readable Lua files.
Their presence does not install the worker, grant device access, or execute any
script. To run them in Janus, use a build with the optional worker. The app seeds
samples once into the configured storage root's `scripts/lua/` without replacing
user files. When the Windows storage and install roots are the same, the installer
and Janus use the same scripts directory and preserve its existing files. Extract
portable editions to a fresh directory rather than unpacking over an active
scripts workspace.

| Platform | Portable and installed reference copies |
| --- | --- |
| Windows | `Janus/scripts/lua/` in ZIP; `scripts/lua/` under the install directory |
| macOS | `Janus.app/Contents/Resources/scripts/lua/` in both ZIP and PKG |
| Linux | `Janus/scripts/lua/` in tar.gz; `/usr/share/janus/scripts/lua/` in the DEB |

The four `preview-*.lua` files demonstrate offline byte handling, parameters,
or sample input. The three `device-*.lua` files require deliberate opt-in with
`run_live:bool=true` and an approved device or listener; none transmits data.
The TCP example opens and closes only the listener explicitly approved for that
run. See comments at the top of each script for its parameter names.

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
before running `python scripts/packaging/build.py`. The portable ZIP contains the signed
EXE; the NSIS setup EXE is signed after assembly. Development signatures are not
for distribution. With no signing mode configured, the packager adds no
signatures.

For separate **Windows Authenticode distribution**, provision an externally issued code-signing
certificate with its signing key accessible to the Windows build account in
`Cert:\CurrentUser\My` (for example through a supported hardware key provider).
On that signing host set `JANUS_WINDOWS_SIGNING=release`,
`JANUS_WINDOWS_SIGNING_THUMBPRINT`, and `JANUS_WINDOWS_TIMESTAMP_URL` to the
HTTPS URL supplied by the timestamp authority. The packager aborts if the
signer is missing, untrusted, self-signed, expired, or either executable lacks a
verifiable timestamped signature. Signed files are hashed after signing.
This optional mode is not the hosted GitHub release signature; do not substitute a
development signature for it. The generated NSIS uninstaller is not signed separately.

## Acceptance before distribution

Verify the native archive and installer separately on clean machines. Launch,
check the icon/version, save a preference and recording, upgrade and uninstall,
and confirm the user data survived. Confirm OS signing/notarization expectations
before any public release. CI checks archive structure and installer generation;
those checks do not exercise an actual installation.

### Capacity-only Mac exception / macOS 容量例外

Official version tags normally build Windows, Linux and macOS. One independent
Ubuntu eligibility job reads the exact run's latest Jobs and Checks API data.
Mac may be omitted only when its official hosted ARM64 allocation failed before
any runner or step was acquired, and the official annotations unambiguously
confirm the capacity failure. User cancellation, test/build/package failure,
ambiguous evidence, and missing Windows/Linux verification block the release.
Legacy unsigned tags cannot use this exception. The protected signer and
publisher each require exactly the gate's two or three platform artifact groups,
checksum files and signatures. Public releases remain immutable: missing Mac
packages return with a future release, never by rewriting a published tag.

正式标签默认完整发布三个平台。只有 GitHub 官方 ARM64 托管机在执行任何步骤前
明确分配失败且官方注释完全匹配时，才允许仅发布 Windows、Linux；用户取消、
真实编译或测试失败、证据不完整，均阻断发布。签名及哈希验证保持不变。
