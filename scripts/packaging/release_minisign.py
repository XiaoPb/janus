"""Detached Minisign signatures for GitHub's platform checksum manifests."""

import base64
import binascii
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path


def public_key(value):
    """Accept only one canonical, bare Ed25519 Minisign public-key line."""
    try:
        raw = base64.b64decode(value, validate=True)
    except (ValueError, binascii.Error):
        raw = b""
    if len(raw) != 42 or raw[:2] != b"Ed" or base64.b64encode(raw).decode("ascii") != value:
        raise ValueError("Configure a bare Ed25519 JANUS_UPDATE_MINISIGN_PUBLIC_KEY")
    return value


def verify_manifest(manifest, signature, key):
    if signature.is_symlink() or not signature.is_file() or not 0 < signature.stat().st_size <= 4096:
        raise ValueError(f"Missing or invalid Minisign signature: {signature.name}")
    result = subprocess.run(
        [os.environ["JANUS_MINISIGN_BINARY"], "-Vq", "-P", public_key(key),
         "-m", manifest, "-x", signature],
        stdin=subprocess.DEVNULL, capture_output=True, timeout=30,
    )
    if result.returncode:
        raise ValueError(f"Minisign verification failed: {manifest.name}")


def sign_manifests(root, out):
    # The artifact layout/checksums must be exact before the key is used.
    from publish_release import LEGACY_UNSIGNED_TAGS, RunIdentity, packages

    if os.environ.get("GITHUB_EVENT_NAME") != "push" or os.environ.get("GITHUB_REF_TYPE") != "tag":
        raise ValueError("Release signing requires a tag push")
    tag = os.environ["GITHUB_REF_NAME"]
    if not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", tag) or tag in LEGACY_UNSIGNED_TAGS:
        raise ValueError("Invalid signing release tag")
    key = public_key(os.environ["JANUS_UPDATE_MINISIGN_PUBLIC_KEY"])
    secret = os.environ.pop("JANUS_MINISIGN_SECRET_KEY", "")
    password = os.environ.pop("JANUS_MINISIGN_PASSWORD", "")
    if (not secret or not password or "\n" in password or "\r" in password
            or len(secret) > 4096):
        raise ValueError("Release signing credentials are missing or malformed")
    groups = packages(root, tag[1:], RunIdentity.from_env(), selection=os.environ["JANUS_RELEASE_PLATFORMS"])
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as temporary:
        key_file = Path(temporary) / "minisign.key"
        with os.fdopen(os.open(key_file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w",
                       encoding="ascii", newline="\n") as file:
            file.write(secret.replace("\r\n", "\n").rstrip("\n") + "\n")
        for _, items in groups:
            manifest = items[-1].path
            signature = out / (manifest.name + ".minisig")
            result = subprocess.run(
                [os.environ["JANUS_MINISIGN_BINARY"], "-S", "-s", key_file,
                 "-m", manifest, "-x", signature],
                input=(password + "\n").encode("utf8"), capture_output=True, timeout=120,
            )
            if result.returncode:
                raise ValueError(f"Minisign signing failed: {manifest.name}")
            verify_manifest(manifest, signature, key)


if __name__ == "__main__":
    try:
        sign_manifests(Path(sys.argv[1]), Path(sys.argv[2]))
    except (ValueError, OSError, KeyError, subprocess.TimeoutExpired) as error:
        # Never print the signer's captured output or credentials.
        raise SystemExit(f"Signing stopped: {type(error).__name__}") from None
