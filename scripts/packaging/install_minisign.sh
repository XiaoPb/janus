#!/usr/bin/env bash
# Official, SHA-256-pinned upstream Linux x86_64 executable for release CI.
set -euo pipefail
dir="$(mktemp -d "${RUNNER_TEMP}/janus-minisign.XXXXXX")"
cd "$dir"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' --retry 3 \
  -o minisign.tar.gz https://github.com/jedisct1/minisign/releases/download/0.12/minisign-0.12-linux.tar.gz
sha256sum --check --strict <<'SUMS'
9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73  minisign.tar.gz
SUMS
tar -xOzf minisign.tar.gz minisign-linux/x86_64/minisign > minisign
chmod 755 minisign
printf 'JANUS_MINISIGN_BINARY=%s/minisign\n' "$dir" >> "$GITHUB_ENV"
