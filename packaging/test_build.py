"""Offline tests for package staging. No native installers or keys required."""
import os
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import Mock, patch

import build


class Packaging(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.exe = self.root / "janus-ui.exe"
        self.exe.write_bytes(b"ui")
        self.worker = self.root / "janus-automation-lua.exe"
        self.worker.write_bytes(b"worker")
        self.enterContext(patch.object(build, "BINARY", self.exe))
        self.enterContext(patch.object(build, "OUT", self.root))
        self.enterContext(patch.dict(os.environ, JANUS_WITH_LUA="true"))

    def test_windows_packages(self):
        for enabled in (False, True):
            with self.subTest(enabled=enabled):
                os.environ["JANUS_WITH_LUA"] = str(enabled).lower()
                tmp = self.root / str(enabled)
                signed = []
                with patch.object(build, "windows_signing", return_value=signed.append), \
                        patch.object(build.subprocess, "run") as nsis:
                    archive, installer = build.windows(tmp)
                self.assertEqual("/DWITH_LUA" in nsis.call_args.args[0], enabled)
                expected = [tmp / "Janus" / self.exe.name]
                if enabled:
                    expected.append(tmp / "Janus" / self.worker.name)
                self.assertEqual(signed, [*expected, installer])
                with zipfile.ZipFile(archive) as files:
                    self.assertEqual("Janus/Lua-LICENSE" in files.namelist(), enabled)
                    self.assertEqual("Janus/" + self.worker.name in files.namelist(), enabled)

    def test_windows_unsigned_first_release_only(self):
        tag = dict(
            GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="tag", GITHUB_REF_NAME="v0.1.0",
            JANUS_WINDOWS_SIGNING="unsigned", JANUS_UNSIGNED_WINDOWS_V010="true",
            JANUS_WITH_LUA="false",
        )
        with patch.object(build, "VERSION", "0.1.0"), patch.dict(os.environ, tag):
            self.assertIsNone(build.windows_signing())
            with patch.object(build.subprocess, "run") as native:
                archive, _ = build.windows(self.root / "first-release")
            native.assert_called_once()
            self.assertEqual(native.call_args.args[0][0], "makensis")
            with zipfile.ZipFile(archive) as files:
                self.assertEqual(files.read("Janus/janus-ui.exe"), b"ui")

        for version, changes in [
            ("0.1.1", {"GITHUB_REF_NAME": "v0.1.1"}),
            ("0.1.1", {}),
            ("0.1.0", {"GITHUB_REF_NAME": "v0.1.1"}),
            ("0.1.0", {"GITHUB_EVENT_NAME": "workflow_dispatch"}),
            ("0.1.0", {"JANUS_UNSIGNED_WINDOWS_V010": "false"}),
            ("0.1.0", {"JANUS_WINDOWS_SIGNING": "development"}),
        ]:
            with self.subTest(version=version, changes=changes), \
                    patch.object(build, "VERSION", version), \
                    patch.dict(os.environ, {**tag, **changes}):
                with self.assertRaisesRegex(ValueError, "require trusted release signing"):
                    build.windows_signing()

    def test_unix_paths(self):
        binary = self.root / "janus-ui"
        binary.write_bytes(b"ui")
        binary.with_name("janus-automation-lua").write_bytes(b"worker")
        with patch.object(build, "BINARY", binary):
            for relative in ("Janus.app/Contents/MacOS", "usr/bin", "Janus"):
                folder = self.root / relative
                self.assertEqual(build.stage_executables(folder),
                                 [folder / binary.name, folder / "janus-automation-lua"])

    def test_missing_worker_fails_before_signing(self):
        self.worker.unlink()
        signer = Mock()
        with self.assertRaises(ValueError):
            build.stage_executables(self.root / "dst", signer)
        signer.assert_not_called()

    def test_default_excludes_stale_workers(self):
        del os.environ["JANUS_WITH_LUA"]
        self.assertFalse(build.with_lua())
        os.environ["JANUS_WITH_LUA"] = "typo"
        with self.assertRaises(ValueError):
            build.with_lua()


if __name__ == "__main__":
    unittest.main()
