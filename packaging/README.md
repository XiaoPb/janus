# Janus desktop packages

In GitHub Actions, open **Desktop checks**, choose a branch and **Run workflow**,
then enable **Build portable and installer artifacts after tests**. Branch pushes
and pull requests only run tests. Manual branch builds can upload Actions
artifacts, but never publish a Release. A push of a tag matching the workspace
version (for example `v0.1.0`) runs the publishing pipeline described below.
All three platform test jobs must pass before packaging starts.

### Publish a version tag

`v0.1.0` is a one-time exception: its unsigned Windows packages build on the
hosted Windows runner without a signing identity. The three-platform tests,
tag ancestry and draft/asset verification gates still apply. Only this exact
tag uses the exception. The signing provisions below are required for later tags.

1. Set the workspace version and write the public highlights in
   `docs/releases/v<version>.md`. Merge the reviewed commit to `master`.
   Keep that branch and version-tag creation protected. Do not tag before all
   applicable signing and GitHub prerequisites below are ready.
2. Provision a **dedicated isolated, ephemeral Windows x64 signing runner**,
   limited by a GitHub runner group or equivalent controls to this trusted
   release workflow/ref. Register its label `janus-release-signing`, install
   NSIS, the pinned Rust toolchain prerequisites and PowerShell, and provision
   the real private key for the signing account. Never register an unrestricted
   always-on or personal workstation runner on a public repo. If a sufficiently
   restricted runner cannot be provisioned, keep releases blocked or use a
   managed signing service instead. A protected environment is an additional
   gate, not a substitute for restricting which workflows can target the runner.
3. Create the protected `windows-release-signing` environment, restrict it to
   trusted version tags and set its nonsecret variables
   `JANUS_WINDOWS_SIGNING_THUMBPRINT` and `JANUS_WINDOWS_TIMESTAMP_URL`.
   Only after the environment and the runner are configured, set the repository
   variable `JANUS_RELEASE_SIGNER_READY=true`. Do not store a private key or
   development certificate in the repository, Actions artifacts or workflow.
4. Push the intended version tag. CI requires the tagged commit to be on
   `origin/master`; only the protected Windows tag job can sign packages. CI
   then verifies this exact run attempt's three sets of packages and checksums.
   It builds the title `Janus v<version>` and release body (versioned highlights,
   asset table, SHA-256 values, and commit/CI links), creates a draft and checks
   GitHub's uploaded asset sizes and SHA-256 digests before publishing. A
   prerelease version suffix marks the Release as a prerelease.
5. On a failure, no incomplete Release is made public. Re-run **all jobs**
   on the same workflow run to regenerate the three artifact sets. A retry
   resumes only its own unchanged draft and only reuses fully verified assets.
   If GitHub exposes no digest, an upload is incomplete, or an unrelated draft
   exists, stop and review the draft manually. The workflow does not replace
   existing public Releases or overwrite draft assets.

No release is created when a manual package build succeeds. Except for the
unsigned `v0.1.0` opt-out, tag packaging fails closed without trusted Windows signing. macOS still uses ad hoc signing
for the app and an unsigned PKG; it is not notarized.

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

Outputs: target/packages. Only public executables, bundle metadata, icons, licenses
and the explicit set of Lua source examples are packaged, never the entire build directory. Portable means unpack and
run, not a fully static build: Linux needs compatible desktop libraries, a working
graphics driver and Bluetooth stack for BLE. On installed builds use a writable
user storage location, not /usr/bin or the signed macOS app bundle.

NSIS updates only application executables, licenses, the shipped source examples,
shortcut and uninstall metadata. Close Janus before upgrading. Existing Lua sources are not overwritten.
Uninstall leaves all scripts intact and removes the program directory only when
empty; recordings, logs and preferences remain. The Linux and macOS packages
contain no cleanup scripts.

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
verifiable timestamped signature. Signed files are hashed after signing. Except for unsigned `v0.1.0`, Windows
version-tag builds enforce the same policy. No version-tag build can use development mode.
The protected release signing host needs the real signing identity before a
version tag is pushed; a thumbprint alone cannot provision a private key. The generated
NSIS uninstaller is not signed separately.

## Acceptance before distribution

Verify the native archive and installer separately on clean machines. Launch,
check the icon/version, save a preference and recording, upgrade and uninstall,
and confirm the user data survived. Confirm OS signing/notarization expectations
before any public release. CI checks archive structure and installer generation;
those checks do not exercise an actual installation.
