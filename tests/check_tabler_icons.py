"""Offline integrity and SVG allowlist check. No network or third-party dependencies."""

import hashlib
import json
from pathlib import Path
import re
import xml.etree.ElementTree as ET

BASE = Path(__file__).resolve().parents[1]
ROOT = BASE / "assets/icons/tabler"
MANIFEST_SHA256 = "ad641bd706afe1114736fd5b91b6bec87ac95a73aab0ab20e60bc0ccf81a4a60"
SVG = "{http://www.w3.org/2000/svg}"


def checked(path, digest):
    data = path.read_bytes()
    if path.is_symlink() or hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"unexpected file or digest: {path}")
    return data


def main():
    manifest = json.loads(checked(ROOT / "manifest.json", MANIFEST_SHA256))
    if (manifest["source"], manifest["tag"], manifest["commit"]) != (
        "https://github.com/tabler/tabler-icons", "v3.58.0",
        "652b8a72d96705a6f975cef1ba1552953af001aa",
    ):
        raise ValueError("unexpected upstream")
    checked(ROOT / "LICENSE", manifest["licenseSha256"])
    if {p for p in ROOT.parent.iterdir() if p.is_dir() or p.suffix == ".svg"} != {ROOT} or ROOT.is_symlink():
        raise ValueError("unexpected icon provider")
    paths = set()
    keys = set()
    for icon in manifest["icons"]:
        key, src = icon["key"], icon["upstreamPath"]
        if key in keys or not re.fullmatch(r"[A-Z][A-Za-z0-9]*", key):
            raise ValueError(f"invalid or duplicate key: {key}")
        keys.add(key)
        if not re.fullmatch(r"icons/(?:outline|filled)/[a-z0-9-]+[.]svg", src):
            raise ValueError(f"invalid upstream path: {src}")
        path = src.removeprefix("icons/")
        if path in paths or Path(path).stem != icon["name"]:
            raise ValueError(f"duplicate or mismatched asset: {path}")
        paths.add(path)
        data = checked(ROOT / path, icon["sha256"])
        if not re.fullmatch(rb"<!--(?:(?!-->).)*-->\s*<svg[^!&?]+", data, re.S):
            raise ValueError(f"unexpected declaration or entity: {src}")
        node = ET.fromstring(data)
        attrs = {"width": "24", "height": "24", "viewBox": "0 0 24 24"}
        if key == "Record":
            attrs.update({"fill": "currentColor"})
        else:
            attrs.update({"fill": "none", "stroke": "currentColor", "stroke-width": "2",
                          "stroke-linecap": "round", "stroke-linejoin": "round"})
        if (node.tag != SVG + "svg" or not len(node) or (node.text or "").strip()
                or node.attrib != attrs or path.startswith("filled/") != (key == "Record")):
            raise ValueError(f"unexpected svg: {src}")
        for child in node:
            if (child.tag != SVG + "path" or len(child) or child.text
                    or (child.tail or "").strip() or set(child.attrib) != {"d"}
                    or not re.fullmatch(r"[MmZzLlHhVvCcSsQqTtAaEe0-9., +\-]+", child.attrib["d"])):
                raise ValueError(f"unexpected path: {src}")
    actual = {p.relative_to(ROOT).as_posix() for p in ROOT.rglob("*") if p.is_file()}
    if actual != paths | {"LICENSE", "manifest.json", ".gitattributes", "NOTICE.md"}:
        raise ValueError("missing or unregistered files")
    print(f"Tabler Icons: {len(keys)} semantic IDs, {len(paths)} SVGs, license verified")


if __name__ == "__main__":
    main()
