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

Janus 的 GitHub 更新检查将构建时固定的公钥用于验签，并对照该平台发布资产声明的摘要。它不会下载到用户目录、运行或替换安装包；从浏览器下载后的文件请按上述步骤校验。Minisign 不授予 Windows SmartScreen 或 macOS Gatekeeper 信任。Microsoft Store 的 MSIX 仍由微软签名和更新。

### 密钥保管

- `JANUS_UPDATE_MINISIGN_PUBLIC_KEY` 是公开的 GitHub Actions 仓库变量。签名版构建通过 `JANUS_REQUIRE_SIGNED_UPDATES=true` 要求存在有效公钥，并将公钥编译进应用；私钥不进入编译环境。
- 加密私钥 `JANUS_MINISIGN_SECRET_KEY` 和口令 `JANUS_MINISIGN_PASSWORD` 分开存为 GitHub Actions 的 `release-minisign` 环境 Secret。该环境仅接受发布标签，并需要仓库维护者批准；仅签名任务可读。不要将私钥、密码、备份或恢复材料加入 Git、构建产物、日志或发布附件。
- 本机离线备份放在仓库外。轮换前先规划旧版信任迁移：已发布客户端不会因为仓库变量改变就信任新公钥；不应把改变量当作完整轮换。

## English

Starting with v0.3.0, Windows, macOS, and Linux GitHub releases use one **Ed25519 Minisign** release key. Each platform has a `*-SHA256SUMS` manifest and matching `*-SHA256SUMS.minisig`. The signature covers the manifest, which records the SHA-256 of each package. v0.1.0 and v0.2.0 are not retroactively signed; verify the first upgrade to v0.3.0 manually.

1. Download a package, its platform’s checksum manifest, and the matching signature from the same GitHub Release.
2. Run the Minisign command above with the pinned public key from a trusted copy of the project documentation or a known-good build.
3. Hash the downloaded package and compare it with its exact filename entry in the verified manifest. Stop if the signature is missing or invalid, the entry is missing or duplicated, or the digest differs.

Janus pins the release public key at build time. Its GitHub update check verifies the signature and compares the platform’s published asset digests before offering the Release link; it does not download or install updates. Verify browser downloads manually. Minisign does not confer SmartScreen or Gatekeeper trust. Microsoft Store manages the Store MSIX signature and updates.

Only the public key is injected at build time. Keep the encrypted private key, passphrase, and recovery material outside Git, build artifacts, logs, and public Releases. In Actions, the key and passphrase live in the release-tag-only, reviewer-protected `release-minisign` environment. Existing binaries do not learn a rotated key merely because a repository variable changed.
