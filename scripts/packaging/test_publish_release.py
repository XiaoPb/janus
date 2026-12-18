"""Offline checks for package verification and the draft-only publish sequence."""

import hashlib
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from publish_release import PLATFORMS, check_uploads, file_asset, main, packages, publish, release_body
from release_minisign import public_key, sign_manifests


TAG = "v0.2.0"
SIGNED_TAG = "v0.3.0"
SHA = "1" * 40
TITLE = f"Janus {TAG}"
BODY = "reviewed notes\n<!-- exact attempt marker -->"


def upload(asset):
    return {
        "name": asset.path.name,
        "size": asset.size,
        "state": "uploaded",
        "digest": f"sha256:{asset.digest}",
    }


class FakeGitHub:
    def __init__(self, prior=None, assets=None):
        self.release = prior
        self.assets = assets or []
        self.calls = []

    def check_tag(self, tag, sha):
        self.calls.append(("tag", tag, sha))

    def collection(self, path):
        self.calls.append(("list", path))
        if path == "releases":
            return [] if self.release is None else [self.release.copy()]
        assert path == "releases/123/assets"
        return list(self.assets)

    def request(self, path, *, method="GET", document=None, asset=None):
        self.calls.append((method, path))
        if method == "POST" and path == "releases":
            assert document["draft"] is True
            self.release = {"id": 123, "html_url": "test", **document}
            return self.release.copy()
        if method == "POST" and path == "releases/123/assets":
            self.assets.append(upload(asset))
            return self.assets[-1].copy()
        if method == "PATCH" and path == "releases/123":
            assert document == {"draft": False}
            self.release["draft"] = False
            return self.release.copy()
        if method == "GET" and path == "releases/123":
            return self.release.copy()
        raise AssertionError((method, path))


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.make_packages(self.root, TAG)
        self.groups = packages(self.root, TAG[1:], "1")
        self.expected = {a.path.name: a for _, group in self.groups for a in group}

    @staticmethod
    def make_packages(root, tag):
        for runner, platform, _, *suffixes in PLATFORMS:
            group = root / f"janus-{runner}-1"
            group.mkdir()
            stem = f"janus-{tag[1:]}-{platform}"
            assets = []
            for ext in suffixes:
                package = group / (stem + ext)
                package.write_text(f"fixture package {platform}{ext}")
                assets.append(file_asset(package))
            (group / (stem + "-SHA256SUMS")).write_text(
                "".join(f"{a.digest}  {a.path.name}\n" for a in assets), encoding="ascii"
            )

    def run_publish(self, api):
        publish(api, TAG, SHA, TITLE, BODY, self.expected)

    def test_exact_files_checksums_and_body(self):
        self.assertEqual(len(self.expected), 12)
        body = release_body("test/janus", TAG, SHA, "77", "curated notes", self.groups)
        self.assertIn("curated notes", body)
        self.assertIn("actions/runs/77", body)
        for name, asset in self.expected.items():
            self.assertIn(name, body)
            if not name.endswith("SHA256SUMS"):
                self.assertIn(asset.digest, body)
        with self.assertRaisesRegex(ValueError, "three platform artifacts"):
            packages(self.root, TAG[1:], "2")
        any_file = next(iter(self.expected.values())).path
        any_file.write_text("tampering")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            packages(self.root, TAG[1:], "1")

    def test_each_additional_format_is_required(self):
        for suffix in (".msi", ".dmg", ".AppImage"):
            with self.subTest(suffix=suffix):
                asset = next(item for name, item in self.expected.items() if name.endswith(suffix))
                payload = asset.path.read_bytes()
                asset.path.unlink()
                try:
                    with self.assertRaisesRegex(ValueError, "Missing or unexpected release files"):
                        packages(self.root, TAG[1:], "1")
                finally:
                    asset.path.write_bytes(payload)

    def test_signed_release_does_not_fallback(self):
        env = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="tag", GITHUB_REF_NAME=SIGNED_TAG,
                   JANUS_RELEASE_COMMIT=SHA, GITHUB_REPOSITORY="unit/janus",
                   GITHUB_RUN_ATTEMPT="1", GITHUB_RUN_ID="77")
        with patch.dict(os.environ, env), patch("publish_release.tomllib.loads", return_value={
            "workspace": {"package": {"version": SIGNED_TAG[1:]}}
        }):
            with self.assertRaisesRegex(ValueError, "requires its exact signature policy"):
                main(self.root)

    def test_minisign_key_format(self):
        key = "RWQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        self.assertEqual(public_key(key), key)
        for invalid in ("", "untrusted comment:\n" + key, key + "\n", key.replace("Q", "X", 1)):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                public_key(invalid)

    @unittest.skipUnless(os.environ.get("JANUS_MINISIGN_BINARY"), "requires pinned Minisign executable")
    def test_sign_verify_real_minisign_rejects_forged_or_missing_files(self):
        with tempfile.TemporaryDirectory() as fixtures:
            tmp = Path(fixtures)
            artifacts = tmp / "artifacts"
            artifacts.mkdir()
            self.make_packages(artifacts, SIGNED_TAG)
            signer = os.environ["JANUS_MINISIGN_BINARY"]
            password = "ephemeral-fixture-minisign"

            def keypair(name):
                pub, sec = tmp / (name + ".pub"), tmp / (name + ".key")
                subprocess.run([signer, "-G", "-p", pub, "-s", sec], check=True,
                               input=f"{password}\n{password}\n".encode(), capture_output=True, timeout=30)
                return pub.read_text("ascii").splitlines()[1], sec.read_text("ascii")

            key, secret = keypair("correct")
            wrong, _ = keypair("wrong")
            signatures = tmp / "signatures"
            env = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="tag", GITHUB_REF_NAME=SIGNED_TAG,
                       GITHUB_RUN_ATTEMPT="1", JANUS_UPDATE_MINISIGN_PUBLIC_KEY=key,
                       JANUS_MINISIGN_SECRET_KEY=secret, JANUS_MINISIGN_PASSWORD=password)
            with patch.dict(os.environ, env):
                sign_manifests(artifacts, signatures)
                self.assertNotIn("JANUS_MINISIGN_SECRET_KEY", os.environ)
                self.assertNotIn("JANUS_MINISIGN_PASSWORD", os.environ)

            def verified(key_to_try=key):
                return packages(artifacts, SIGNED_TAG[1:], "1", signatures=signatures, public_key=key_to_try)

            groups = verified()
            self.assertEqual(sum(len(files) for _, files in groups), 15)
            body = release_body("unit/janus", SIGNED_TAG, SHA, "77", "signed release", groups)
            self.assertIn("Minisign:", body)
            self.assertTrue(all(files[-1].path.name in body for _, files in groups))
            with self.assertRaisesRegex(ValueError, "Minisign verification failed"):
                verified(wrong)
            first = groups[0][1]
            pkg, manifest, signature = first[0].path, first[-2].path, first[-1].path
            sig_data = signature.read_bytes()
            signature.unlink()
            with self.assertRaisesRegex(ValueError, "exactly three platform Minisign signatures"):
                verified()
            signature.write_bytes(sig_data)

            # Forged installer and matching checksum: integrity passes, authenticity does not.
            original = hashlib.sha256(pkg.read_bytes()).hexdigest()
            forged = b"changed package and digest"
            pkg.write_bytes(forged)
            manifest.write_bytes(manifest.read_bytes().replace(
                original.encode(), hashlib.sha256(forged).hexdigest().encode()))
            self.assertEqual(len(packages(artifacts, SIGNED_TAG[1:], "1")), 3)
            with self.assertRaisesRegex(ValueError, "Minisign verification failed"):
                verified()

    def test_draft_assets_tag_then_publish(self):
        api = FakeGitHub()
        self.run_publish(api)
        self.assertFalse(api.release["draft"])
        self.assertEqual(len(api.assets), 12)
        self.assertEqual(api.calls[2], ("POST", "releases"))
        self.assertEqual(api.calls[-3:], [
            ("tag", TAG, SHA), ("GET", "releases/123"), ("PATCH", "releases/123")
        ])

    def test_public_or_other_draft_is_not_modified(self):
        original = dict(id=123, tag_name=TAG, draft=False, name=TITLE, body=BODY, prerelease=False)
        api = FakeGitHub(prior=original)
        with self.assertRaisesRegex(ValueError, "public release already exists"):
            self.run_publish(api)
        self.assertEqual(len(api.calls), 2)
        api = FakeGitHub(prior={**original, "draft": True, "body": "different run"})
        with self.assertRaisesRegex(ValueError, "unrelated or edited draft"):
            self.run_publish(api)
        self.assertEqual(len(api.calls), 2)

    def test_retry_verifies_existing_assets_and_never_clobbers(self):
        current = dict(id=123, html_url="test", tag_name=TAG, draft=True,
                       name=TITLE, body=BODY, prerelease=False)
        first = upload(next(iter(self.expected.values())))
        api = FakeGitHub(prior=current.copy(), assets=[first])
        self.run_publish(api)
        self.assertEqual(len(api.assets), 12)
        self.assertEqual(api.calls.count(("POST", "releases/123/assets")), 11)
        for bad in [{**first, "digest": None}, {**first, "digest": "sha256:invalid"}]:
            with self.subTest(asset=bad):
                api = FakeGitHub(prior=current.copy(), assets=[bad])
                with self.assertRaisesRegex(ValueError, "unverified asset"):
                    self.run_publish(api)
                self.assertTrue(api.release["draft"])
                self.assertNotIn(("PATCH", "releases/123"), api.calls)

    def test_tag_change_after_upload_leaves_the_release_in_draft(self):
        class Retagged(FakeGitHub):
            def check_tag(self, tag, sha):
                if self.assets:
                    raise ValueError("The tag moved")
                super().check_tag(tag, sha)

        api = Retagged()
        with self.assertRaisesRegex(ValueError, "tag moved"):
            self.run_publish(api)
        self.assertEqual(len(api.assets), 12)
        self.assertTrue(api.release["draft"])
        self.assertNotIn(("PATCH", "releases/123"), api.calls)

    def test_downloaded_assets_must_all_match(self):
        assets = [upload(asset) for asset in self.expected.values()]
        self.assertEqual(check_uploads(assets, self.expected, True), self.expected.keys())
        with self.assertRaisesRegex(ValueError, "missing verified"):
            check_uploads(assets[:-1], self.expected, True)
        with self.assertRaisesRegex(ValueError, "unexpected"):
            check_uploads(assets + [assets[0]], self.expected, True)


if __name__ == "__main__":
    unittest.main()
