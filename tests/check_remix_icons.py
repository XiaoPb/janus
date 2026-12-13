"""Offline integrity and SVG allowlist check. No network or third-party dependencies."""

import hashlib
import json
from pathlib import Path
import re
import xml.etree.ElementTree as ET

BASE = Path(__file__).resolve().parents[1]
ROOT = BASE / "assets/icons/remix"
MANIFEST_SHA256 = "69d78dd7f180011aebe8974a24ce916d1a9754e731c71aaf4f24339ce599780e"
SVG = "{http://www.w3.org/2000/svg}"


def checked(path, digest):
    data = path.read_bytes()
    if path.is_symlink() or hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"unexpected file or digest: {path}")
    return data


def main():
    manifest = json.loads(checked(ROOT / "manifest.json", MANIFEST_SHA256))
    if (manifest["source"], manifest["tag"], manifest["commit"]) != (
        "https://github.com/Remix-Design/RemixIcon", "v4.9.1",
        "39eab8b69cadaa47e1bed6a41777b1cd22227c74",
    ):
        raise ValueError("unexpected upstream")
    checked(ROOT / "License", manifest["licenseSha256"])
    paths = set()
    keys = set()
    for icon in manifest["icons"]:
        key, src = icon["key"], icon["upstreamPath"]
        if key in keys or not re.fullmatch(r"[A-Z][A-Za-z0-9]*", key):
            raise ValueError(f"invalid or duplicate key: {key}")
        keys.add(key)
        if not re.fullmatch(r"icons/[A-Za-z &]+/[a-z0-9-]+[.]svg", src):
            raise ValueError(f"invalid upstream path: {src}")
        path = src.removeprefix("icons/")
        paths.add(path)
        data = checked(ROOT / path, icon["sha256"])
        if b"<!" in data or b"<?" in data or b"&" in data:
            raise ValueError(f"unexpected declaration or entity: {src}")
        node = ET.fromstring(data)
        if (node.tag != SVG + "svg" or len(node) != 1 or node.text
                or node.attrib != {"viewBox": "0 0 24 24", "fill": "currentColor"}):
            raise ValueError(f"unexpected svg: {src}")
        child = node[0]
        if (child.tag != SVG + "path" or len(child) or child.text or child.tail
                or set(child.attrib) != {"d"}
                or not re.fullmatch(r"[MmZzLlHhVvCcSsQqTtAaEe0-9., +\-]+", child.attrib["d"])):
            raise ValueError(f"unexpected path: {src}")
    actual = {p.relative_to(ROOT).as_posix() for p in ROOT.rglob("*") if p.is_file()}
    if actual != paths | {"License", "manifest.json", ".gitattributes", "NOTICE.md"}:
        raise ValueError("missing or unregistered files")
    print(f"Remix Icon: {len(keys)} semantic IDs, {len(paths)} SVGs, license verified")


if __name__ == "__main__":
    main()
