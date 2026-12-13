# Janus third-party notices: functional icons

This project uses icons from Remix Icon (https://remixicon.com),
licensed under the Remix Icon License v1.0.

Copyright (c) 2017–2026 Remix Design

These unmodified SVGs are part of Janus, not a standalone icon set.
The [upstream License](License) applies to them, not the Apache-2.0
license covering Janus code. No application logo or native OS control is replaced.

Source: [Remix Icon v4.9.1](https://github.com/Remix-Design/RemixIcon/tree/39eab8b69cadaa47e1bed6a41777b1cd22227c74).
[Manifest](manifest.json) records 42 semantic IDs, 41 files and SHA-256 values.
Copy and WindowRestore intentionally share the file-copy-line graphic.
Paths are relative to this directory after stripping the upstream icons/ prefix.

Release packaging must keep this notice and License together. Both are
also exposed by the Janus UI icon module for a future About/Notices view.
Run python tests/check_remix_icons.py from the workspace root to verify
the offline selection. When upgrading, verify the tag commit and upstream
Git blobs again, then review the license, mapping and pinned digests.
