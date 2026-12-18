"""Verify CI packages and make a GitHub Release public only after asset verification."""

import hashlib
import json
import os
import re
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import HTTPRedirectHandler, Request, build_opener

from release_minisign import verify_manifest

# GitHub artifact names depend on runner.os and runner.arch; release stems use
# Python platform.machine() normalization from build.py.
PLATFORMS = (
    ("Windows-X64", "windows-x86_64", "Windows x64", "-portable.zip", "-setup.exe", ".msi"),
    ("macOS-ARM64", "macos-aarch64", "macOS Apple Silicon", "-portable.zip", ".pkg", ".dmg"),
    ("Linux-X64", "linux-x86_64", "Ubuntu 24.04 x64", "-portable.tar.gz", ".deb", ".AppImage"),
)
LEGACY_UNSIGNED_TAGS = frozenset(("v0.1.0", "v0.2.0"))


@dataclass(frozen=True)
class Asset:
    path: Path
    digest: str
    size: int


def file_asset(path):
    if path.is_symlink() or not path.is_file() or not path.stat().st_size:
        raise ValueError(f"Missing or invalid artifact: {path.name}")
    with path.open("rb") as file:
        digest = hashlib.file_digest(file, "sha256").hexdigest()
    return Asset(path, digest, path.stat().st_size)


def packages(root, version, attempt, *, signatures=None, public_key=None):
    """Require the exact three CI groups and, for signing releases, their signatures."""
    if (signatures is None) != (public_key is None):
        raise ValueError("Both signature directory and public key are required")
    if signatures is not None:
        required = {f"janus-{version}-{platform}-SHA256SUMS.minisig" for _, platform, *_ in PLATFORMS}
        if signatures.is_symlink() or not signatures.is_dir() or {p.name for p in signatures.iterdir()} != required:
            raise ValueError("Expected exactly three platform Minisign signatures")
    directories = {f"janus-{runner}-{attempt}" for runner, *_ in PLATFORMS}
    if {p.name for p in root.iterdir()} != directories:
        raise ValueError("Expected exactly three platform artifacts from this workflow attempt")
    groups = []
    for runner, platform, label, *suffixes in PLATFORMS:
        folder = root / f"janus-{runner}-{attempt}"
        if not folder.is_dir() or folder.is_symlink():
            raise ValueError(f"Invalid artifact group: {folder.name}")
        stem = f"janus-{version}-{platform}"
        names = [*(stem + suffix for suffix in suffixes), stem + "-SHA256SUMS"]
        if {p.name for p in folder.iterdir()} != set(names):
            raise ValueError(f"Missing or unexpected release files: {platform}")
        items = [file_asset(folder / name) for name in names]
        checksums = items[-1].path
        if checksums.stat().st_size > 1024:
            raise ValueError(f"Oversized checksum manifest: {checksums.name}")
        actual = checksums.read_text("ascii").splitlines()
        expected = [f"{asset.digest}  {asset.path.name}" for asset in items[:-1]]
        if sorted(actual) != sorted(expected):
            raise ValueError(f"Checksum mismatch: {checksums.name}")
        if signatures is not None:
            signature = signatures / (checksums.name + ".minisig")
            verify_manifest(checksums, signature, public_key)
            items.append(file_asset(signature))
        groups.append((label, items))
    return groups


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        raise ValueError("Unexpected GitHub API redirect")


class GitHub:
    def __init__(self, repository, token):
        self.repository = repository
        self.opener = build_opener(NoRedirect())
        self.headers = {
            "Authorization": f"Bearer {token}",
            "Accept": "application/vnd.github+json",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "Janus-Release",
        }

    def request(self, path, *, method="GET", document=None, asset=None):
        host = "api.github.com"
        data = None
        headers = self.headers.copy()
        if document is not None:
            data = json.dumps(document).encode()
            headers["Content-Type"] = "application/json"
        if asset is not None:
            host = "uploads.github.com"
            headers["Content-Type"] = "application/octet-stream"
            headers["Content-Length"] = str(asset.size)
            path += f"?name={quote(asset.path.name, safe='')}"
        url = f"https://{host}/repos/{self.repository}/{path}"
        try:
            if asset is not None:
                with asset.path.open("rb") as file:
                    req = Request(url, data=file, method=method, headers=headers)
                    with self.opener.open(req, timeout=120) as response:
                        return json.load(response)
            req = Request(url, data=data, method=method, headers=headers)
            with self.opener.open(req, timeout=30) as response:
                return json.load(response)
        except HTTPError as error:
            # Do not display service response bodies or authorization material.
            raise ValueError(f"GitHub {method} {path} failed (HTTP {error.code})") from None

    def collection(self, path):
        for n in range(1, 101):
            page = self.request(f"{path}?per_page=100&page={n}")
            yield from page
            if len(page) < 100:
                return
        raise ValueError("GitHub API collection exceeds pagination limit")

    def check_tag(self, tag, sha):
        obj = self.request(f"git/ref/tags/{quote(tag, safe='')}")["object"]
        for _ in range(8):  # lightweight tag or bounded chain of annotated tags
            if obj["type"] == "commit" and obj["sha"] == sha:
                return
            if obj["type"] != "tag":
                break
            obj = self.request(f"git/tags/{obj['sha']}")["object"]
        raise ValueError("The remote tag does not point to the verified build commit")


def check_uploads(actual, expected, complete):
    seen = set()
    for upload in actual:
        name = upload["name"]
        asset = expected.get(name)
        if (
            asset is None
            or name in seen
            or upload["state"] != "uploaded"
            or upload["size"] != asset.size
            or upload.get("digest") != f"sha256:{asset.digest}"
        ):
            raise ValueError(f"Draft contains an unexpected, incomplete or unverified asset: {name}")
        seen.add(name)
    if complete and seen != expected.keys():
        raise ValueError("Draft is missing verified release assets")
    return seen


def release_body(repository, tag, sha, run_id, highlights, groups):
    web = f"https://github.com/{repository}"
    lines = [
        highlights.strip(),
        "",
        "## 下载与校验 / Downloads and verification",
        "",
        "| 平台 / Platform | 文件 / Asset | SHA-256 |",
        "| --- | --- | --- |",
    ]
    link = lambda name: f"[{name}]({web}/releases/download/{tag}/{name})"
    for label, items in groups:
        for asset in items:
            if not asset.path.name.endswith(("-SHA256SUMS", "-SHA256SUMS.minisig")):
                lines.append(f"| {label} | {link(asset.path.name)} | `{asset.digest}` |")
    manifests = " · ".join(
        link(asset.path.name) for _, items in groups for asset in items
        if asset.path.name.endswith("-SHA256SUMS")
    )
    signatures = " · ".join(
        link(asset.path.name) for _, items in groups for asset in items
        if asset.path.name.endswith("-SHA256SUMS.minisig")
    )
    lines.extend([
        "",
        f"校验清单 / Checksum files: {manifests}",
        *([f"Minisign: {signatures}"] if signatures else []),
        "",
        f"源码 / Source: [`{sha[:7]}`]({web}/commit/{sha}) · [CI]({web}/actions/runs/{run_id})",
        "",
        f"<!-- janus-release:{tag}:{sha}:{run_id} -->",
    ])
    return "\n".join(lines)


def publish(api, tag, sha, title, body, expected):
    api.check_tag(tag, sha)
    matched = [r for r in api.collection("releases") if r["tag_name"] == tag]
    if len(matched) > 1:
        raise ValueError("More than one release uses this tag; review it manually")
    if matched:
        draft = matched[0]
        if not draft["draft"]:
            raise ValueError("A public release already exists; it will not be changed")
        if draft["name"] != title or draft["body"] != body or draft["prerelease"] != ("-" in tag):
            raise ValueError("An unrelated or edited draft already exists; review it manually")
    else:
        draft = api.request("releases", method="POST", document={
            "tag_name": tag,
            "target_commitish": sha,
            "name": title,
            "body": body,
            "draft": True,
            "prerelease": "-" in tag,
        })
    path = f"releases/{draft['id']}"
    if not draft["draft"] or draft["tag_name"] != tag:
        raise ValueError("Expected an unpublished draft for the verified tag")
    seen = check_uploads(api.collection(f"{path}/assets"), expected, complete=False)
    for name, asset in expected.items():
        if name not in seen:
            api.request(f"{path}/assets", method="POST", asset=asset)
    check_uploads(api.collection(f"{path}/assets"), expected, complete=True)
    api.check_tag(tag, sha)
    fresh = api.request(path)
    if not fresh["draft"] or fresh["tag_name"] != tag or fresh["name"] != title or fresh["body"] != body:
        raise ValueError("The release was changed while packages were uploaded")
    result = api.request(path, method="PATCH", document={"draft": False})
    if result["draft"] or result["tag_name"] != tag:
        raise ValueError("GitHub did not confirm the requested public release")
    print(f"Published {title}: {result['html_url']}")


def main(root, signature_dir=None):
    if os.environ.get("GITHUB_EVENT_NAME") != "push" or os.environ.get("GITHUB_REF_TYPE") != "tag":
        raise ValueError("Public release requires a tag push")
    tag = os.environ["GITHUB_REF_NAME"]
    sha = os.environ["JANUS_RELEASE_COMMIT"]
    repository = os.environ["GITHUB_REPOSITORY"]
    attempt = os.environ["GITHUB_RUN_ATTEMPT"]
    run_id = os.environ["GITHUB_RUN_ID"]
    if (
        not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", tag)
        or not re.fullmatch(r"[0-9a-f]{40}", sha)
        or not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository)
        or not (attempt.isascii() and attempt.isdigit() and run_id.isascii() and run_id.isdigit())
    ):
        raise ValueError("Invalid GitHub release identity")
    repo = Path(__file__).resolve().parents[2]
    version = tomllib.loads((repo / "Cargo.toml").read_text("utf8"))["workspace"]["package"]["version"]
    if tag != f"v{version}":
        raise ValueError("Tag and package versions differ")
    signed = tag not in LEGACY_UNSIGNED_TAGS
    if signed != (signature_dir is not None):
        raise ValueError("This release requires its exact signature policy")
    groups = packages(root, version, attempt, signatures=signature_dir,
                      public_key=os.environ["JANUS_UPDATE_MINISIGN_PUBLIC_KEY"] if signed else None)
    notes = (repo / "docs/releases" / f"{tag}.md").read_text("utf8")
    if not notes.strip():
        raise ValueError("Add reviewed release highlights before publishing")
    body = release_body(repository, tag, sha, run_id, notes, groups)
    expected = {item.path.name: item for _, items in groups for item in items}
    publish(GitHub(repository, os.environ["GH_TOKEN"]), tag, sha, f"Janus {tag}", body, expected)


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) == 3 else None)
    except (ValueError, OSError, KeyError) as error:
        raise SystemExit(f"Release stopped: {error}") from None
