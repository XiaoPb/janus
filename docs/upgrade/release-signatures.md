# GitHub 发布签名与校验 / GitHub release signatures

## 中文

从 v0.3.0 开始， Windows、macOS、Linux GitHub 安装包与便携包使用同一套 **Ed25519 Minisign** 发布密钥。每个平台发布一份 `*-SHA256SUMS` 和对应的 `*-SHA256SUMS.minisig`。签名保护的是完整校验清单，清单逐一记录该平台所有下载包的 SHA-256；安装包不因添加此签名而改变格式。v0.1.0 和 v0.2.0 不会回补签名，从旧版迁移到 v0.3.0 时请先手动验证。

### 手动验证下载包

1. 从同一个 GitHub Release 下载对应系统和架构的安装包、`*-SHA256SUMS` 和 `*-SHA256SUMS.minisig`。
2. 安装 [Minisign](https://jedisct1.github.io/minisign/)，用下方发布公钥校验清单。公钥应从已信任的项目文档或构建取得，**不要**信任与待验证的安装包一起提供的陌生公钥。
3. 校验通过后，将下载包的 SHA-256 与清单中**文件名完全一致**的那一行比较。任何验签失败、缺失或重复记录、哈希不一致都应停止安装。

```sh
# 将 <stem> 替换为该发布中实际的版本、平台与架构文件名前缀
minisign -Vm "<stem>-SHA256SUMS" -P RWSSf06z/hKdw5rpt5AKzZTBW1L3QTaewPLRuemOE5/jJijyZhV5cDXV
# Linux:
sha256sum "<download>"
# macOS:
shasum -a 256 "<download>"
```

Windows PowerShell 使用 `Get-FileHash -Algorithm SHA256 -LiteralPath '<download>'`。哈希大小写无关。只有清单验签和包哈希都吻合才算通过。

Janus 构建时固定公钥。检查更新时先校验整个平台清单签名，去核对 GitHub 发布资产声明的 SHA-256。Windows x64 对可确认的便携版、按用户安装的 NSIS Setup EXE 和 MSI（含已验证的自定义注册安装位置）提供“下载更新”和“重启更新”，各自只匹配同类包。自定义安装位置仅在当前用户的安装器注册信息及交付标记能够验证实际安装时支持更新；原生安装器更新保留该位置，不会自行迁移。无法识别的安装维持手动更新。下载与执行前均验证实际文件及对应已签名清单。正常窗口不会触发自动重启；请先停止连接、录制、OTA、Lua、MCP任务并保存草稿，再点击重启。安装类型不明或 macOS/Linux/MSIX 旁载版仍支持手动签名校验与更新。Microsoft Store 版仍交给商店。Minisign 不授予 SmartScreen 或 Gatekeeper 信任。

### 密钥保管

- `JANUS_UPDATE_MINISIGN_PUBLIC_KEY` 是公开的 GitHub Actions 仓库变量。签名版构建通过 `JANUS_REQUIRE_SIGNED_UPDATES=true` 要求存在有效公钥，并将公钥编译进应用；私钥不进入编译环境。
- 加密私钥 `JANUS_MINISIGN_SECRET_KEY` 和口令 `JANUS_MINISIGN_PASSWORD` 分开存为 GitHub Actions 的 `release-minisign` 环境 Secret。该环境仅接受 `v*` 发布标签。自 v0.3.0 发布完成后，发布检查与打包通过后自动签名，不再需要逐次人工审批；仅签名任务可读。不要将私钥、密码、备份或恢复材料加入 Git、构建产物、日志或发布附件。
- 本机离线备份放在仓库外。轮换前先规划旧版信任迁移：已发布客户端不会因为仓库变量改变就信任新公钥；不应把改变量当作完整轮换。

## English

Starting with v0.3.0, Windows, macOS, and Linux GitHub releases use one **Ed25519 Minisign** release key. Each platform has a `*-SHA256SUMS` manifest and matching `*-SHA256SUMS.minisig`. The signature covers the manifest, which records the SHA-256 of each package. v0.1.0 and v0.2.0 are not retroactively signed; verify the first upgrade to v0.3.0 manually.

1. Download a package, its platform’s checksum manifest, and the matching signature from the same GitHub Release.
2. Run the Minisign command above with the pinned public key from a trusted copy of the project documentation or a known-good build.
3. Hash the downloaded package and compare it with its exact filename entry in the verified manifest. Stop if the signature is missing or invalid, the entry is missing or duplicated, or the digest differs.

Janus pins the release public key at build time. Its update check verifies the platform manifest against the published asset digests. On recognized Windows x64 portable, per-user NSIS Setup EXE and per-user MSI deliveries (including a verified custom registered install location), Download update streams only the matching package and verifies its exact SHA-256. Restart to update repeats verification and waits for the old application process. Disconnect devices, stop recording, OTA, automation and MCP, and save drafts first. There is no automatic restart. The portable replacement keeps recovery copies of managed program files and preserves user scripts. Native installers handle their own package registration; MSI will not prompt a computer reboot automatically. macOS/Linux, unknown installation types, and sideloaded MSIX retain the signed release link/manual upgrade path. Microsoft Store manages Store MSIX updates. Verify browser downloads manually. Minisign does not confer SmartScreen or Gatekeeper trust.

Only the public key is injected at build time. Keep the encrypted private key, passphrase, and recovery material outside Git, build artifacts, logs, and public Releases. In Actions, the key and passphrase stay in the `release-minisign` environment, restricted to `v*` tags. Starting after v0.3.0, successful release checks and packaging trigger signing automatically without per-release approval. Existing binaries do not learn a rotated key merely because a repository variable changed.

## Restart update implementation and next platform adapters

Windows x64: the UI explicitly downloads one artifact and shows progress, then
offers Restart to update. Failed downloads can be tried again; the first
implementation is not a persistent/resumable downloader across application
exits. A private copy of the installed executable revalidates the signed
manifest and the selected package under a retained read handle, waits for the
specific old process, and applies only to the matching installation. Portable
ZIP verifies and stages a file allowlist before replacement, preserves existing
Lua source files, and rolls back on known replacement/launch failures. The MSI
transaction manages its own product registration/rollback; Setup uses native
silent installation with a local program-file recovery copy. System restart
requests never automatically restart Windows. Custom NSIS Setup and MSI
locations are supported only when the current-user installer registration
and delivery marker verify the existing installation. Native updates preserve
that exact destination; unrecognized installations retain manual updates.

Planned macOS: distinguish system-managed PKG receipts from manually placed
Janus.app bundles; verify and stage the complete signed ZIP bundle and use
platform code-signing checks, preserve Application Support, and only replace
when the destination is writable and the old process exited. A PKG that
requires authorization must keep the native user-consent flow. DMG remains
a manual distribution format unless its provenance and target are explicit.

Planned Linux: identify a real AppImage file rather than replacing a temporary
mount, use exact signed AppImage with executable permission and atomic swap;
use the portable tar archive with a fixed allowlist for portable installations.
Debian packages remain managed by the package manager, never replace /usr/bin
behind dpkg's back or automatically elevate. Validate these adapters on their
native systems before advertising Restart to update there.

### Automatic checks, downloads and package routes

Once the current privacy policy is accepted, release checks default to enabled
and run at hourly intervals. Recognized Windows channels also default to
automatic background downloads; either preference can be explicitly disabled.
Each release has at most one automatic download attempt per interval unless
a new release becomes available. Cancelling/discarding suppresses further
automatic downloads of that tag for the current session. A verified package
raises a Settings gear red dot and opens the About update panel on click.
Restart is still a separate deliberate action and the live-operation guard
remains mandatory. No background installer or system reboot is triggered.

Automatic routing first attempts the canonical HTTPS package URL. On a
transport failure, timeout or HTTP failure, it tries at most one attempt on
each of gh-proxy.com, hk.gh-proxy.org and gh-proxy.org. Explicit direct or
custom routing uses just that one endpoint, with no fallback. The displayed
www.gh-proxy.org preset resolves to canonical gh-proxy.org. Individual
transfers have a 30-second first-response/idle-progress deadline and a bounded
total duration. If an alternate route remains, an automatic attempt may
switch after a full 60-second window below 32 KiB/s and more than 1 MiB
remaining. Explicit and final-route transfers are not subject to this speed
threshold. There is no automatic retry on invalid redirects, integrity
failure, cancellation or local file error. Each attempt streams to the private
temporary file, discards partial bytes before trying the next route, and
validates the unchanged publisher-signed file name, length and SHA-256.

Public proxies are third-party services without a guarantee of availability
or speed, and receive ordinary connection metadata and the public package URL.
Release discovery, manifests and Minisign signatures always come directly
from GitHub. No route is applied to device transports, local files,
credentials or MCP. Store-managed editions never check GitHub; macOS/Linux
continue signed release checks and manual download until a native installer
adapter is independently validated.

For first installation, choose an empty dedicated folder; never install over a portable copy or another delivery. Windows custom paths are accepted only with the matching current-user installer registration and delivery marker. Legacy fixed-path registrations stay compatible. Silent native updates receive the exact existing destination and must not relocate the installation.

### CI partial retry and artifact identity

All three platforms test and package on the same per-platform matrix runner when an explicit package build or version tag requests packages. Signing remains on a separate protected runner. Stable Actions artifact names bind the workflow run ID, exact event SHA and runner platform. An internal producer provenance record additionally binds the verified checkout commit, workspace version/tag, Lua Worker choice, producer attempt and manifest SHA-256. Older successful platform attempts may be reused only within that same run/commit; the signer and publisher independently validate the exact package sets, every actual hash and provenance, and the publisher verifies the current Minisign signatures. The provenance file is not a public release asset; public asset names and update trust rules are unchanged. Failed jobs can be retried without rebuilding already successful platforms.

## macOS 托管机容量例外 / macOS runner capacity exception

独立的只读发布资格门禁仅在 GitHub 官方 ARM64 托管机于执行任何步骤前明确分配失败时，
才允许发布 Windows、Linux 两个平台。Windows、Linux 的完整签名与哈希校验仍是必需条件；
发布标题和正文会说明 macOS 暂缺，已公开的 Release 不修改。Mac 更新器只在本版本完全没有
Mac 资产且恰好存在 Windows、Linux 两个完整平台资产集合时跳过它。任何 Mac 资产存在但不完整，
仍必须停止；选中的较新兼容版本继续按原规则验 Minisign 签名。已发布的旧 Mac 客户端需等到
下一次包含 Mac 的版本才能获得这一兼容性改进。

The independent read-only release eligibility gate may authorize two-platform
publication solely for the official zero-step hosted ARM64 allocation failure.
Windows and Linux still require the complete signed asset sets; Mac absence is
explicitly stated in title and notes. Existing public releases are not modified.
The Mac updater skips a release only if no Mac asset exists and the complete
other platform asset metadata is present. Any advertised incomplete Mac assets
still fail closed, and the chosen compatible newer release retains unchanged
Minisign verification. Existing older Mac clients require a later Mac build
to receive this compatibility behavior.
