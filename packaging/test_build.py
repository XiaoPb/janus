"""Offline tests for package staging. No native installers or keys required."""
import os
import re
import tarfile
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
                    examples = {name for name in files.namelist()
                                if name.startswith("Janus/scripts/lua/") and name.endswith(".lua")}
                    self.assertEqual(examples,
                                     {f"Janus/scripts/lua/{name}" for name in build.LUA_EXAMPLES})
                    self.assertFalse(any(name.startswith("Janus/examples/lua/")
                                         for name in files.namelist()))
                    for name in build.LUA_EXAMPLES:
                        source = build.ROOT / "crates/janus-tools/assets/automation" / name
                        self.assertEqual(files.read(f"Janus/scripts/lua/{name}"),
                                         source.read_bytes())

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

    def test_nsis_contains_only_explicit_repo_examples(self):
        installer = (build.ROOT / "packaging/windows.nsi").read_text(encoding="utf8")
        self.assertEqual(re.findall(r'!insertmacro \$\{Action\} "([^"]+\.lua)"', installer),
                         list(build.LUA_EXAMPLES))
        self.assertRegex(installer, (
            r'SetOutPath "\$INSTDIR\\scripts\\lua"\s+SetOverwrite off\s+'
            r'!insertmacro LuaExamples InstallLuaSource\s+SetOverwrite lastused'
        ))
        uninstall = installer.split('Section "Uninstall"', 1)[1]
        self.assertNotRegex(uninstall, r'(?im)^\s*(?:!insertmacro LuaExamples|Delete.*\.lua|RMDir.*\\scripts)')
        self.assertNotRegex(uninstall, r'(?im)^\s*RMDir\s+/r')

    def test_native_payload_staging_and_portable_examples(self):
        binary = self.root / "janus-ui"
        binary.write_bytes(b"ui")
        binary.with_name("janus-automation-lua").write_bytes(b"worker")
        expected = set(build.LUA_EXAMPLES)

        def names(path):
            return {item.name for item in path.glob("*.lua")}

        def native_tool(*cmd, cwd=None):
            match cmd:
                case ["ditto", "-c", "-k", "--keepParent", app, archive]:
                    with zipfile.ZipFile(archive, "w") as out:
                        for item in app.rglob("*"):
                            if item.is_file():
                                out.write(item, item.relative_to(app.parent).as_posix())
                case ["pkgutil", "--payload-files", _]:
                    return "\n".join(x.relative_to(stage).as_posix()
                                     for x in (stage / "Janus.app").rglob("*") if x.is_file())
                case ["tar", "-czf", archive, "-C", cwd, "Janus"]:
                    with tarfile.open(archive, "w:gz") as out:
                        out.add(cwd / "Janus", arcname="Janus")
                case ["tar", "-tzf", archive]:
                    with tarfile.open(archive, "r:gz") as src:
                        return "\n".join(src.getnames())
                case ["dpkg-shlibdeps", "-O", *_]:
                    return "shlibs:Depends=libc6"
                case ["dpkg", "--print-architecture"]:
                    return "amd64"
                case ["dpkg-deb", "--contents", _]:
                    return "\n".join("./" + x.relative_to(stage / "pkg").as_posix()
                                     for x in (stage / "pkg").rglob("*") if x.is_file())
            return ""

        for enabled in (False, True):
            with self.subTest(enabled=enabled):
                os.environ["JANUS_WITH_LUA"] = str(enabled).lower()
                with patch.object(build, "BINARY", binary), patch.object(build, "run", side_effect=native_tool):
                    stage = self.root / f"macos-{enabled}"
                    archive, _ = build.macos(stage)
                    examples = stage / "Janus.app/Contents/Resources/scripts/lua"
                    self.assertEqual(names(examples), expected)
                    with zipfile.ZipFile(archive) as payload:
                        self.assertTrue(all(f"Janus.app/Contents/Resources/scripts/lua/{name}"
                                            in payload.namelist() for name in expected))

                    stage = self.root / f"linux-{enabled}"
                    archive, _ = build.linux(stage)
                    self.assertEqual(names(stage / "pkg/usr/share/janus/scripts/lua"), expected)
                    with tarfile.open(archive, "r:gz") as payload:
                        self.assertTrue(all(f"Janus/scripts/lua/{name}" in payload.getnames()
                                            for name in expected))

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
