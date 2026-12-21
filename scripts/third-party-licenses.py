#!/usr/bin/env python3
"""Refresh About's offline catalog from Cargo's locked, target-specific builds."""
import argparse
import hashlib
import json
import os
import re
import subprocess
import time
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import urlopen

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "target" / "third-party" / "catalog.json"
CACHE = OUTPUT.parent / "spdx"
TARGETS = (
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
)
NOTICE = re.compile(r"^(licenses?|copying|notice|copyright|unlicense)(?:$|[_. -])", re.I)
PACKAGE = re.compile(r"^(\S+) v(\S+)")
SPDX_REVISION = "31ba1a50e5397e00a304dbadc76531740e89ee48"  # v3.29.0
SPDX_TEXT_SHA256 = {
    "Apache-2.0": "074e6e32c86a4c0ef8b3ed25b721ca23aca83df277cd88106ef7177c354615ff",
    "MIT": "b05785f9f18e6716bab63424b11454513b9943a222595b70411009202fc592b5",
    "Zlib": "bfb1112d49db5b1daecdfef24bd7e2f3ea0bafb33aa67aa0ab51e2bf8407c03d",
}
VENDORED = {"gh-rpc": "MIT", "rpc": "MIT"}  # third_party/README.md (ComBridge)


def cargo(*args):
    return subprocess.check_output(["cargo", *args], cwd=ROOT, encoding="utf-8")


def resolve(target, worker=False):
    name = "janus-automation-lua" if worker else "janus-ui"
    flags = ["--features", "janus-automation-lua/worker"] if worker else []
    metadata = json.loads(cargo("metadata", "--locked", "--format-version", "1",
                                "--filter-platform", target, *flags))
    lookup = {(p["name"], p["version"]): p for p in metadata["packages"]}
    internal = set(metadata["workspace_members"])
    # Cargo tree selects the actual package and enabled features; metadata alone
    # collects the whole workspace and can unify unrelated optional dependencies.
    tree = cargo("tree", "--locked", "--target", target, "-p", name,
                 "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}", *flags)
    keys = {PACKAGE.match(line).groups() for line in tree.splitlines() if line.strip()}
    result = [lookup[key] for key in sorted(keys) if lookup[key]["id"] not in internal]
    if len(lookup) != len(metadata["packages"]):
        raise RuntimeError("Ambiguous name/version in Cargo metadata; resolve by source ID")
    return result


def original_files(package):
    root = Path(package["manifest_path"]).parent
    explicit = package["license_file"]
    paths = {
        path for path in root.rglob("*")
        if path.is_file()
        and (NOTICE.match(path.name)
             or any(part.lower() in {"license", "licenses"} for part in path.relative_to(root).parts[:-1]))
        and not any(part in {"target", ".git"} for part in path.relative_to(root).parts)
    }
    if explicit:
        paths.add(root / explicit)
    return [(path.relative_to(root).as_posix(), path) for path in sorted(paths, key=lambda x: x.as_posix())]


# When an upstream crate offers alternatives, select one for this notice view.
# An unconditional AND term is retained, as is a selected WITH exception.
PREFERRED = (
    "MIT", "Apache-2.0", "BSD-3-Clause", "BSD-2-Clause", "ISC", "0BSD",
    "Zlib", "BSL-1.0", "MIT-0", "CC0-1.0", "Unlicense",
)
# Known SPDX identifiers supported by this inventory. Review any new
# identifier explicitly rather than silently inventing or dropping a notice.
KNOWN_LICENSES = set(PREFERRED) | {"MPL-2.0", "Unicode-3.0"}
KNOWN_EXCEPTIONS = {"LLVM-exception"}
IDENTIFIER = r"[A-Za-z0-9][A-Za-z0-9.:-]*(?:\+)?"
TOKEN = re.compile(rf"\s*({IDENTIFIER}|[()])")


def alternatives(expression):
    """Expand SPDX OR choices into conjunctions; WITH binds to one license."""
    tokens = []
    expression = expression.strip()
    while expression:
        token = TOKEN.match(expression)
        if not token:
            raise ValueError(f"Invalid SPDX syntax at {expression!r}")
        tokens.append(token[1])
        expression = expression[token.end():]
    i = 0

    def consume(token):
        nonlocal i
        if i < len(tokens) and tokens[i] == token:
            i += 1
            return True
        return False

    def identifier():
        nonlocal i
        if i == len(tokens) or tokens[i] in {"AND", "OR", "WITH", "(", ")"}:
            raise ValueError("Expected SPDX license or exception ID")
        i += 1
        return tokens[i - 1]

    def atom():
        if consume("("):
            options = either()
            if not consume(")"):
                raise ValueError("Missing ')' in SPDX expression")
            return options
        term = identifier()
        if consume("WITH"):
            term += " WITH " + identifier()
        return [(term,)]

    def both():
        options = atom()
        while consume("AND"):
            right = atom()
            options = [a + b for a in options for b in right]
        return options

    def either():
        options = both()
        while consume("OR"):
            options.extend(both())
        return options

    result = either()
    if i != len(tokens):
        raise ValueError("Unexpected token at end of SPDX expression")
    return result


def references(term):
    return term.split(" WITH ")


def pick_license(expression, originals):
    choices = alternatives(expression)

    def rank(terms):
        base = [references(term)[0] for term in terms]
        # Do not select an unknown or copyleft option instead of an explicit
        # permissive alternative merely because its source text is present.
        return (sum(sid not in PREFERRED for sid in base),
                sum(sid not in originals for term in terms for sid in references(term)),
                sum(PREFERRED.index(sid) if sid in PREFERRED else len(PREFERRED) for sid in base),
                terms)

    return " AND ".join(dict.fromkeys(min(choices, key=rank)))


def validate_selection(selected):
    for term in selected.split(" AND "):
        ids = references(term)
        if ids[0] not in KNOWN_LICENSES:
            raise ValueError(f"Unreviewed SPDX license {ids[0]!r}")
        if len(ids) > 1 and ids[1] not in KNOWN_EXCEPTIONS:
            raise ValueError(f"Unreviewed SPDX exception {ids[1]!r}")


def original_terms(files):
    known = set()
    for label, body in files:
        # Root license documents represent the crate itself; nested notices
        # may cover vendored code and must not decide the primary license.
        if "/" in label or not NOTICE.match(label):
            continue
        stem = Path(label).name.lower()
        header = body[:2500].lower()
        for sid, name, snippet in [
            ("MIT", r"^(license[-_. ]mit(?:[_. ]|$)|mit[-_. ]license)", "permission is hereby granted, free of charge"),
            ("Apache-2.0", r"^(license[-_. ]apache|apache[-_. ]license)", "version 2.0, january 2004"),
            ("ISC", r"^license[-_. ]isc", "isc license"),
            ("BSD-2-Clause", r"^license[-_. ]bsd[-_. ]2", "bsd 2-clause"),
            ("BSD-3-Clause", r"^license[-_. ]bsd[-_. ]3", "bsd 3-clause"),
            ("Unicode-3.0", r"^license[-_. ]unicode", "unicode license v3"),
            ("0BSD", r"^license[-_. ]0bsd", "zero-clause bsd"),
            ("Zlib", r"^license[-_. ]zlib", "this software is provided 'as-is'"),
            ("LLVM-exception", r"^license[-_. ]llvm", "llvm exception"),
            ("Unlicense", r"^unlicense", "this is free and unencumbered software"),
        ]:
            if re.search(name, stem) or snippet in header:
                known.add(sid)
    return known



def generate(offline=False):
    texts = {}
    spdx = {}
    entries = {}

    def save(text):
        key = hashlib.sha256(text.encode("utf-8")).hexdigest()
        texts[key] = text
        return key

    def reference(identifier):
        if identifier not in spdx:
            path = CACHE / SPDX_REVISION / f"{identifier}.txt"
            cached = path.is_file()
            if cached:
                data = path.read_bytes()
            else:
                if offline:
                    raise ValueError(f"No cached SPDX text for {identifier!r}; generate online")
                url = f"https://raw.githubusercontent.com/spdx/license-list-data/{SPDX_REVISION}/text/{identifier}.txt"
                for attempt in range(3):
                    try:
                        with urlopen(url, timeout=20) as response:
                            data = response.read()
                        break
                    except OSError as error:
                        permanent = isinstance(error, HTTPError) and error.code not in {429, 500, 502, 503, 504}
                        if permanent or attempt == 2:
                            raise ValueError(f"Cannot retrieve SPDX reference text {identifier!r}: {error}") from error
                        time.sleep(2 ** attempt)
            expected = SPDX_TEXT_SHA256.get(identifier)
            if expected and hashlib.sha256(data).hexdigest() != expected:
                raise ValueError(f"SPDX reference text {identifier!r} does not match its pinned SHA-256")
            if not cached:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            spdx[identifier] = data.decode("utf-8")
        return [f"SPDX: {identifier}", save(spdx[identifier])]

    def row(key, declared, target, worker_only, original):
        item = entries.get(key)
        if item is None:
            source_texts = [(label, file.read_text(encoding="utf-8-sig", errors="strict"))
                            for label, file in original]
            known = original_terms(source_texts)
            try:
                selected = pick_license(declared, known)
                validate_selection(selected)
            except ValueError as error:
                raise ValueError(f"{key[0]} {key[1] or ''}: {error}") from error
            selected_ids = list(dict.fromkeys(
                sid for term in selected.split(" AND ") for sid in references(term)
            ))
            matched, supplemental = [], []
            for label, body in source_texts:
                destination = (matched if original_terms([(label, body)]).intersection(selected_ids)
                               else supplemental)
                destination.append([label, save(body)])
            has_license = any(re.match(r"^licen[cs]e|^copying|^unlicense", Path(label).name, re.I)
                              for label, _ in matched + supplemental)
            fallback = []
            if " OR " in declared or not has_license:
                fallback = [reference(sid) for sid in selected_ids if sid not in known]
            files = matched + fallback + supplemental
            if not files or any(not texts[digest].strip() for _, digest in files):
                raise RuntimeError(f"No readable license document for {key}")
            item = entries[key] = {"name": key[0], "version": key[1], "license": selected, "declared": declared,
                                   "targets": [], "worker_targets": [], "documents": files}
        item["worker_targets" if worker_only else "targets"].append(target)

    def component(package, target, worker_only):
        key = package["name"], package["version"]
        declared = package["license"] or VENDORED.get(package["name"])
        if not declared:
            raise RuntimeError(f"No declared license for {key}")
        # Cargo accepts historical slash notation in manifests as an OR.
        license = re.sub(r"\s*/\s*", " OR ", declared)
        row(key, license, target, worker_only, original_files(package))

    tabler = ROOT / "assets" / "icons" / "tabler"
    lucide = ROOT / "assets" / "icons" / "lucide"
    tabler_version = json.loads((tabler / "manifest.json").read_text(encoding="utf-8"))["tag"]
    lua = ROOT / "scripts" / "packaging" / "Lua-LICENSE"
    lua_version = lua.read_text(encoding="utf-8").splitlines()[0].removeprefix("Lua ")
    for target in TARGETS:
        base = resolve(target)
        core = {(p["name"], p["version"]) for p in base}
        for package in base:
            component(package, target, False)
        for package in resolve(target, worker=True):
            if (package["name"], package["version"]) not in core:
                component(package, target, True)
        row(("Tabler Icons", tabler_version), "MIT", target, False,
            [("LICENSE", tabler / "LICENSE"), ("NOTICE.md", tabler / "NOTICE.md")])
        # The single vendored SVG has no recorded release number.
        row(("Lucide icon", None), "ISC", target, False, [("LICENSE", lucide / "LICENSE")])
        row(("Lua", lua_version), "MIT", target, True, [("LICENSE", lua)])
    return {"lock": hashlib.sha256((ROOT / "Cargo.lock").read_bytes().replace(b"\r\n", b"\n")).hexdigest(),
            "libraries": sorted(entries.values(), key=lambda x: (x["name"].casefold(), x["version"] or "")),
            "texts": texts}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail if refresh would modify the catalog")
    parser.add_argument("--offline", action="store_true", help="use only cached Cargo and SPDX inputs")
    parser.add_argument("--output", type=Path, default=OUTPUT, help="override the generated file path")
    args = parser.parse_args()
    if args.offline:
        os.environ["CARGO_NET_OFFLINE"] = "true"
    try:
        catalog = generate(offline=args.offline)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    data = json.dumps(catalog, ensure_ascii=False, sort_keys=True, indent=2) + "\n"
    if args.check:
        if not args.output.exists() or args.output.read_text(encoding="utf-8") != data:
            parser.error("Catalog stale: run python scripts/third-party-licenses.py")
    else:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(data, encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
