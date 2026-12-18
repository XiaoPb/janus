"""Export the shared app help to a separate, reviewable GitHub Wiki directory."""
from __future__ import annotations

import argparse
import json
import posixpath
import re
import shutil
from pathlib import Path

DOCS = Path(__file__).resolve().parents[1] / "docs"
WIKI = "https://github.com/XiaoPb/janus/wiki"
ASSETS = "https://raw.githubusercontent.com/wiki/XiaoPb/janus/"
LANGUAGES = ("zh-CN", "en")
LINK = re.compile(r"(\[[^\]\n]*\]\()([^)\s]+)\)")
FENCE = re.compile(r"^\s*([`~])\1{2,}")
SAFE_ID = re.compile(r"[a-z0-9.-]+")


def walk(modules):
    for module in modules:
        yield from module.get("sections", [])
        yield from walk(module.get("modules", []))


def wiki_name(page_id, language):
    if not SAFE_ID.fullmatch(page_id):
        raise ValueError(f"Invalid page ID: {page_id}")
    if page_id == "home":
        slug = "Home"
    elif page_id.startswith("lua."):
        slug = page_id.replace(".", "-")
    else:
        slug = page_id.removesuffix(".guide")
    return slug + ("-en" if language == "en" else "")


def anchor_slug(name):
    # Catalog heading names are unique in each translated document.
    return re.sub(r"[^-\w]", "", name.lower().replace(" ", "-"))


def render(source, source_path, lookup, images):
    lines = []
    fence_char = None

    def link(match):
        target = match[2]
        if "://" in target or target.startswith("mailto:"):
            return match[0]
        path, sep, fragment = target.partition("#")
        destination = (
            posixpath.normpath(posixpath.join(posixpath.dirname(source_path), path))
            if path else source_path
        )
        if destination in lookup:
            slug, anchors = lookup[destination]
            url = f"{WIKI}/{slug}"
            if sep:
                if fragment not in anchors:
                    raise ValueError(f"{source_path}: unregistered anchor {target!r}")
                url += "#" + anchors[fragment]
        elif destination in images and not sep:
            url = ASSETS + destination.removeprefix("help/")
        else:
            raise ValueError(f"{source_path}: unregistered link {target!r}")
        return match[1] + url + ")"

    for line in source.splitlines():
        fence = FENCE.match(line)
        if fence is not None and (fence_char is None or fence[1] == fence_char):
            fence_char = fence[1] if fence_char is None else None
            lines.append(line)
        else:
            lines.append(line if fence_char else LINK.sub(link, line))
    return "\n".join(lines) + "\n"


def export(output):
    index = json.loads((DOCS / "help/index.json").read_text(encoding="utf-8"))
    pages = [index["home"], *walk(index["modules"])]
    lookup = {}
    all_slugs = set()
    images = set()
    for page in pages:
        for screenshot in page.get("screenshots", []):
            if not SAFE_ID.fullmatch(screenshot["id"]):
                raise ValueError(f"Invalid image ID: {screenshot['id']}")
            images.add(f"help/images/{screenshot['id']}.jpg")
        for language in LANGUAGES:
            slug = wiki_name(page["id"], language)
            path = page[language]
            if not path.startswith(("help/", "guides/lua/")) or posixpath.normpath(path) != path:
                raise ValueError(f"Unexpected documentation path: {path}")
            if slug.casefold() in all_slugs or path in lookup:
                raise ValueError(f"Duplicate Wiki page: {slug}")
            all_slugs.add(slug.casefold())
            lookup[path] = slug, {
                anchor["id"]: anchor_slug(anchor["headings"][language])
                for anchor in page.get("anchors", [])
            }

    files = {}
    for page in pages:
        for language, other in (LANGUAGES, LANGUAGES[::-1]):
            path = page[language]
            source = (DOCS / path).read_text(encoding="utf-8")
            if page["id"] not in {"home", "lua.guide", "lua.api"}:
                label = "English" if other == "en" else "简体中文"
                relative = posixpath.relpath(page[other], posixpath.dirname(path))
                heading, newline, body = source.partition("\n")
                if not newline or not heading.startswith("# "):
                    raise ValueError(f"{path}: expected a page heading")
                source = f"{heading}\n\n[{label}]({relative})\n\n{body.lstrip()}"
            files[f"{lookup[path][0]}.md"] = render(source, path, lookup, images)

    sidebar = [f"[简体中文]({WIKI}/Home) · [English]({WIKI}/Home-en)", ""]

    def groups(modules, depth=0):
        for module in modules:
            indent = "  " * depth
            title = module["titles"]
            sidebar.append(f"{indent}- **{title['zh-CN']} / {title['en']}**")
            for page in module.get("sections", []):
                zh, en = (lookup[page[language]][0] for language in LANGUAGES)
                sidebar.append(
                    f"{indent}  - [{page['titles']['zh-CN']}]({WIKI}/{zh}) · [EN]({WIKI}/{en})"
                )
            groups(module.get("modules", []), depth + 1)

    groups(index["modules"])
    files["_Sidebar.md"] = "\n".join(sidebar) + "\n"
    if any(not (DOCS / image).is_file() for image in images):
        raise ValueError("Catalog references an absent screenshot")
    output.mkdir(parents=True, exist_ok=True)
    if any(output.iterdir()):
        raise ValueError("Export destination must be empty; use a staging directory, not a checkout")
    for name, source in sorted(files.items()):
        (output / name).write_text(source, encoding="utf-8", newline="\n")
    (output / "images").mkdir()
    for image in sorted(images):
        shutil.copyfile(DOCS / image, output / "images" / Path(image).name)
    print(f"Exported {len(pages) * 2} bilingual pages and {len(images)} screenshots: {output}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New, empty export directory")
    args = parser.parse_args()
    try:
        export(args.output)
    except (OSError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
