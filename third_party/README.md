# Third-party protocol sources

`gh-uprotocol/` is the unmodified tracked tree from ComBridge's
`libs/gh-uprotocol` at commit
`1e49bcb5c8b1110ecb8ea206092be626376670d1`.
Its upstream origin and provenance are preserved in
[UPSTREAM.md](gh-uprotocol/UPSTREAM.md). The original Cargo manifest
declares `MIT OR Apache-2.0`. The implementer confirmed authorized reuse in Janus;
preserve the upstream provenance and license declaration.

The Janus adapter is outside the vendor tree. The root lockfile is used when
building Janus; the vendor lockfile is retained for independent verification.

`protocol_rust/` is the unmodified tracked workspace from the same ComBridge
commit, `libs/protocol_rust`. Janus uses `rpc` and `gh-rpc` only through outside
adapters; the other workspace members and lockfile are kept as source evidence,
not deployed or executed by Janus. The implementer confirmed authorized reuse in Janus.
The ComBridge README states a project-level MIT license. Preserve the original
files and provenance. This change does not push or publish a build.
