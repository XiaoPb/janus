# Third-party protocol sources

`gh-uprotocol/` is the unmodified tracked tree from ComBridge's
`libs/gh-uprotocol` at commit
`1e49bcb5c8b1110ecb8ea206092be626376670d1`.
Its upstream origin and provenance are preserved in
[UPSTREAM.md](gh-uprotocol/UPSTREAM.md). The original Cargo manifest
declares `MIT OR Apache-2.0`. Confirm the applicable attribution and license
notices before redistributing Janus binaries or this vendored tree.
This local integration does not authorize redistribution.

The Janus adapter is outside the vendor tree. The root lockfile is used when
building Janus; the vendor lockfile is retained for independent verification.
The old RPC crates are not included.
