"""Verify CI packages and make a GitHub Release public only after asset verification."""

import hashlib
import json
import os
import re
import subprocess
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


PROVENANCE = "janus-ci-provenance.json"


@dataclass(frozen=True)
class RunIdentity:
    run_id: str
    event_sha: str
    commit: str
    attempt: int
    tag: str
    with_lua: bool

    def __post_init__(self):
        if (not re.fullmatch(r"[1-9][0-9]*", self.run_id)
                or not re.fullmatch(r"[0-9a-f]{40}", self.event_sha)
                or not re.fullmatch(r"[0-9a-f]{40}", self.commit)
                or type(self.attempt) is not int or self.attempt < 1
                or type(self.with_lua) is not bool
                or (self.tag and not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", self.tag))):
            raise ValueError("Invalid CI artifact run identity")

    @classmethod
    def from_env(cls):
        attempt = os.environ["GITHUB_RUN_ATTEMPT"]
        lua = os.environ["JANUS_WITH_LUA"]
        ref_type = os.environ["GITHUB_REF_TYPE"]
        if not re.fullmatch(r"[1-9][0-9]*", attempt) or lua not in {"true", "false"} or ref_type not in {"tag", "branch"}:
            raise ValueError("Invalid CI artifact producer context")
        return cls(os.environ["GITHUB_RUN_ID"], os.environ["GITHUB_SHA"],
                   os.environ["JANUS_RELEASE_COMMIT"], int(attempt),
                   os.environ["GITHUB_REF_NAME"] if ref_type == "tag" else "", lua == "true")

    def artifact_name(self, runner):
        return f"janus-package-{self.run_id}-{self.event_sha}-{runner}"

    def require_version(self, version):
        if not re.fullmatch(r"\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", version):
            raise ValueError("Invalid CI artifact version")
        if self.tag and (self.tag != f"v{version}" or not self.with_lua):
            raise ValueError("Tag artifact version or Lua policy differs")


def package_files(folder, version, platform, suffixes, *, provenance):
    if folder.is_symlink() or not folder.is_dir():
        raise ValueError(f"Invalid artifact group: {folder.name}")
    stem = f"janus-{version}-{platform}"
    names = [*(stem + suffix for suffix in suffixes), stem + "-SHA256SUMS"]
    expected_files = set(names) | ({PROVENANCE} if provenance else set())
    if {p.name for p in folder.iterdir()} != expected_files:
        raise ValueError(f"Missing or unexpected release files: {platform}")
    items = [file_asset(folder / name) for name in names]
    checksums = items[-1].path
    if checksums.stat().st_size > 1024:
        raise ValueError(f"Oversized checksum manifest: {checksums.name}")
    actual = checksums.read_text("ascii").splitlines()
    expected = [f"{asset.digest}  {asset.path.name}" for asset in items[:-1]]
    if sorted(actual) != sorted(expected):
        raise ValueError(f"Checksum mismatch: {checksums.name}")
    return items


def provenance_document(identity, version, runner, platform, manifest_digest):
    return {"schema": 1, "run_id": identity.run_id, "event_sha": identity.event_sha,
            "commit": identity.commit, "attempt": identity.attempt, "tag": identity.tag,
            "version": version, "runner": runner, "platform": platform,
            "with_lua": identity.with_lua, "manifest_sha256": manifest_digest}


def write_provenance(folder, version, runner, identity):
    """Record the same-run producer; never include this internal file in a Release."""
    identity.require_version(version)
    match = next((row for row in PLATFORMS if row[0] == runner), None)
    if match is None:
        raise ValueError("Unexpected CI packaging runner")
    _, platform, _, *suffixes = match
    items = package_files(folder, version, platform, suffixes, provenance=False)
    metadata = provenance_document(identity, version, runner, platform, items[-1].digest)
    with (folder / PROVENANCE).open("x", encoding="utf8", newline="\n") as file:
        json.dump(metadata, file, sort_keys=True, indent=2)
        file.write("\n")


def unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate CI provenance field")
    return result


def verify_provenance(folder, identity, version, runner, platform, manifest_digest):
    path = folder / PROVENANCE
    if path.is_symlink() or not path.is_file() or not 0 < path.stat().st_size <= 4096:
        raise ValueError(f"Missing or invalid CI provenance: {runner}")
    actual = json.loads(path.read_text("utf8"), object_pairs_hook=unique_object)
    if not isinstance(actual, dict) or type(actual.get("schema")) is not int or type(actual.get("with_lua")) is not bool:
        raise ValueError(f"Invalid CI provenance schema: {runner}")
    produced = actual.get("attempt")
    if type(produced) is not int or not 1 <= produced <= identity.attempt:
        raise ValueError(f"Invalid CI producer attempt: {runner}")
    expected = provenance_document(identity, version, runner, platform, manifest_digest)
    # A successful platform from a previous partial attempt belongs to this
    # same run/commit. It may be reused, but no future/cross-run artifact may.
    expected["attempt"] = produced
    if actual != expected:
        raise ValueError(f"CI provenance mismatch: {runner}")


def selected_platforms(selection, identity):
    if selection == "all":
        return PLATFORMS
    if selection == "win-linux-capacity" and identity.tag and identity.tag not in LEGACY_UNSIGNED_TAGS:
        return tuple(row for row in PLATFORMS if row[0] != "macOS-ARM64")
    raise ValueError("Invalid trusted release platform selection")


def packages(root, version, identity, *, signatures=None, public_key=None, selection="all"):
    """Require exactly the trusted gate's same-run groups and signatures."""
    platforms = selected_platforms(selection, identity)
    identity.require_version(version)
    if (signatures is None) != (public_key is None):
        raise ValueError("Both signature directory and public key are required")
    if signatures is not None:
        required = {f"janus-{version}-{platform}-SHA256SUMS.minisig" for _, platform, *_ in platforms}
        if signatures.is_symlink() or not signatures.is_dir() or {p.name for p in signatures.iterdir()} != required:
            raise ValueError("Expected exact platform Minisign signatures")
    directories = {identity.artifact_name(runner) for runner, *_ in platforms}
    if root.is_symlink() or not root.is_dir() or {p.name for p in root.iterdir()} != directories:
        raise ValueError("Expected exact platform artifacts from this workflow run and SHA")
    groups = []
    for runner, platform, label, *suffixes in platforms:
        folder = root / identity.artifact_name(runner)
        items = package_files(folder, version, platform, suffixes, provenance=True)
        checksums = items[-1].path
        verify_provenance(folder, identity, version, runner, platform, items[-1].digest)
        if signatures is not None:
            signature = signatures / (checksums.name + ".minisig")
            verify_manifest(checksums, signature, public_key)
            items.append(file_asset(signature))
        groups.append((label, items))
    return groups


def workspace_version():
    repo = Path(__file__).resolve().parents[2]
    return tomllib.loads((repo / "Cargo.toml").read_text("utf8"))["workspace"]["package"]["version"]


def record_provenance(folder):
    identity = RunIdentity.from_env()
    checked_out = subprocess.check_output(["git", "rev-parse", "HEAD^{commit}"], text=True).strip()
    if checked_out != identity.commit:
        raise ValueError("Packaging checkout does not match verified workflow commit")
    runner = f'{os.environ["RUNNER_OS"]}-{os.environ["RUNNER_ARCH"]}'
    write_provenance(folder, workspace_version(), runner, identity)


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


def release_body(repository, tag, sha, run_id, highlights, groups, *, selection="all"):
    web = f"https://github.com/{repository}"
    lines = [
        highlights.strip(),
        "",
        *(["**发布说明 / Availability:** 本次 GitHub 托管 macOS ARM64 runner 未能分配，"
           "仅提供 Windows、Linux 安装包；macOS 请继续使用上一可用版本。"
           " / The hosted macOS ARM64 runner was unavailable before any job step ran. "
           "Only Windows and Linux packages are included; Mac users should use the previous available version.", ""]
          if selection == "win-linux-capacity" else []),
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
    identity = RunIdentity.from_env()
    run_id = identity.run_id
    if (
        not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", tag)
        or not re.fullmatch(r"[0-9a-f]{40}", sha)
        or not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository)
        or identity.commit != sha or identity.tag != tag
    ):
        raise ValueError("Invalid GitHub release identity")
    repo = Path(__file__).resolve().parents[2]
    version = workspace_version()
    if tag != f"v{version}":
        raise ValueError("Tag and package versions differ")
    signed = tag not in LEGACY_UNSIGNED_TAGS
    if signed != (signature_dir is not None):
        raise ValueError("This release requires its exact signature policy")
    selection = os.environ["JANUS_RELEASE_PLATFORMS"]
    groups = packages(root, version, identity, signatures=signature_dir, selection=selection,
                      public_key=os.environ["JANUS_UPDATE_MINISIGN_PUBLIC_KEY"] if signed else None)
    notes = (repo / "docs/releases" / f"{tag}.md").read_text("utf8")
    if not notes.strip():
        raise ValueError("Add reviewed release highlights before publishing")
    body = release_body(repository, tag, sha, run_id, notes, groups, selection=selection)
    expected = {item.path.name: item for _, items in groups for item in items}
    title = f"Janus {tag}" + (" (Windows / Linux)" if selection == "win-linux-capacity" else "")
    publish(GitHub(repository, os.environ["GH_TOKEN"]), tag, sha, title, body, expected)


if __name__ == "__main__":
    try:
        if sys.argv[1:2] == ["--record-provenance"]:
            if len(sys.argv) != 3:
                raise ValueError("Expected --record-provenance <package directory>")
            record_provenance(Path(sys.argv[2]))
        elif len(sys.argv) in {2, 3}:
            main(Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) == 3 else None)
        else:
            raise ValueError("Expected package and optional signature directories")
    except (ValueError, OSError, KeyError) as error:
        raise SystemExit(f"Release stopped: {error}") from None
