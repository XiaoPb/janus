"""Offline tests for package staging. No native installers or keys required."""
import os
import re
import struct
import subprocess
import time
import tarfile
import tempfile
import unittest
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path
from unittest.mock import Mock, patch

import build
import windows_msi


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
        # Native expanded packages are verified by the following CI build step.
        # This staging suite mocks native tools, regardless of the caller env.
        self.enterContext(patch.dict(os.environ, JANUS_WITH_LUA="true",
                                     JANUS_EXPANDED_PACKAGES="false"))

    def test_dmg_capacity_includes_payload_and_filesystem_headroom(self):
        source = self.root / "image-source"
        source.mkdir()
        (source / "nested").mkdir()
        with (source / "nested" / "binary").open("wb") as f:
            f.truncate(200 * 1024 * 1024)
        size = build.dmg_capacity_mib(source)
        self.assertGreaterEqual(size, 314)
        for i in range(100):
            (source / str(i)).touch()
        self.assertGreater(build.dmg_capacity_mib(source), size)

    def test_dmg_passes_explicit_capacity_and_checks_mounted_payload(self):
        tmp = self.root / "dmg"
        tmp.mkdir()
        app = tmp / "Janus.app"
        app.mkdir()
        calls = []

        def native_tool(*cmd, cwd=None):
            calls.append(cmd)
            if cmd[0] == "ditto":
                cmd[2].mkdir()
                (cmd[2] / "binary").write_bytes(b"binary")
            return ""

        with patch.object(build, "run", side_effect=native_tool), \
                patch.object(Path, "symlink_to"), \
                patch.object(Path, "readlink", return_value=Path("/Applications")):
            build.macos_dmg(tmp, app)
        create = next(cmd for cmd in calls if cmd[:2] == ("hdiutil", "create"))
        self.assertEqual(create[create.index("-size") + 1], "128m")
        self.assertTrue(any(cmd[:2] == ("hdiutil", "verify") for cmd in calls))
        self.assertTrue(any(cmd[:2] == ("codesign", "--verify") for cmd in calls))
        self.assertEqual(calls[-1][:2], ("hdiutil", "detach"))

    def test_macos_distribution_has_custom_application_location(self):
        distribution = self.root / "Distribution.xml"
        build.macos_distribution(distribution, "test.janus", "component.pkg")
        build.verify_macos_distribution(distribution, "test.janus")
        tree = ET.parse(distribution)
        choice = tree.find("choice")
        del choice.attrib["customLocation"]
        tree.write(distribution)
        with self.assertRaisesRegex(ValueError, "location customization"):
            build.verify_macos_distribution(distribution, "test.janus")

    def test_one_matrix_runner_tests_and_packages_each_platform(self):
        workflow = (build.ROOT / ".github/workflows/desktop.yml").read_text("utf8")
        jobs = set(re.findall(r"(?m)^  ([a-z_]+):\s*$", workflow.split("jobs:\n", 1)[1]))
        self.assertEqual(jobs, {"third_party_licenses", "desktop", "release_eligibility", "minisign_release", "release"})
        desktop = workflow.split("  desktop:\n", 1)[1].split("  release_eligibility:\n", 1)[0]
        for step in ("Compile and run noninteractive tests", "test_native_windows_install_upgrade_uninstall",
                     "cargo build --locked --release -p janus-ui", "scripts/packaging/build.py"):
            self.assertIn(step, desktop)
        self.assertLess(desktop.index("test_native_windows_install_upgrade_uninstall"),
                        desktop.index("Compile and run noninteractive tests"))
        self.assertLess(desktop.index("Compile and run noninteractive tests"),
                        desktop.index("cargo build --locked --release -p janus-ui"))
        self.assertIn("JANUS_BUILD_PACKAGES == 'true'", desktop)
        self.assertIn("janus-package-${{ github.run_id }}-${{ github.sha }}-${{ runner.os }}-${{ runner.arch }}", desktop)
        self.assertNotIn("github.run_attempt", workflow)
        self.assertIn("overwrite: true", desktop)
        self.assertIn("environment: release-minisign", workflow)
        gate = workflow.split("  release_eligibility:\n", 1)[1].split("  minisign_release:\n", 1)[0]
        self.assertIn("actions: read", gate)
        self.assertIn("checks: read", gate)
        self.assertNotIn("JANUS_MINISIGN_SECRET_KEY", gate)
        self.assertIn("!cancelled()", gate)
        self.assertEqual(workflow.count("JANUS_RELEASE_PLATFORMS: ${{ needs.release_eligibility.outputs.platforms }}"), 2)
        self.assertEqual(workflow.count("pattern: janus-package-${{ github.run_id }}-${{ github.sha }}-*"), 2)
        self.assertIn("cancel-in-progress: ${{ github.ref_type != 'tag' && github.event_name != 'workflow_dispatch' }}", workflow)

    def test_native_installers_offer_location_and_retain_registration(self):
        nsis = (build.PACKAGING / "windows.nsi").read_text("utf8")
        self.assertIn("MUI_PAGE_DIRECTORY", nsis)
        self.assertIn("InstallDirRegKey", nsis)
        self.assertIn('"InstallLocation"', nsis)
        wxs = ET.parse(build.PACKAGING / "windows-msi.wxs")
        ns = {"w": windows_msi.WIX_NS}
        self.assertEqual(wxs.find(".//w:UIRef", ns).get("Id"), "WixUI_InstallDir")
        self.assertEqual(wxs.find(".//w:Property[@Id='WIXUI_INSTALLDIR']", ns).get("Value"), "JANUSFOLDER")
        self.assertIsNotNone(wxs.find(".//w:RegistrySearch[@Name='InstallLocation']", ns))
        self.assertIsNotNone(wxs.find(".//w:RegistryValue[@Name='InstallLocation']", ns))

    def test_nsis_fresh_install_skips_entire_parent_macro(self):
        source = (build.PACKAGING / "windows.nsi").read_text("utf8")
        init = source.split("Function .onInit", 1)[1].split("FunctionEnd", 1)[0]
        self.assertRegex(init, r'StrCmp \$0 "" [A-Za-z_]+\s+\$\{GetParent\}')
        self.assertNotRegex(init, r'StrCmp \$0 "" [+-][0-9]+')

    def test_nsis_normalizes_nonexistent_directory_without_erasing_it(self):
        source = (build.PACKAGING / "windows.nsi").read_text("utf8")
        self.assertIn("Function NormalizeDirectory", source)
        self.assertIn("kernel32::GetFullPathNameW", source)
        self.assertIn("kernel32::GetLongPathNameW", source)
        self.assertNotRegex(source, r'(?m)^\s*GetFullPathName\s+\$(?:INSTDIR|PreviousDir|OtherDir)')

    @unittest.skipUnless(os.name == "nt" and os.getenv("JANUS_NATIVE_INSTALLERS") == "true",
                         "requires a disposable native Windows packaging runner")
    def test_native_windows_install_upgrade_uninstall(self):
        import winreg
        setup_key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\XiaoPb.Janus"
        msi_key = windows_msi.REGISTRY
        for key in (setup_key, msi_key):
            for view in (winreg.KEY_WOW64_32KEY, winreg.KEY_WOW64_64KEY):
                try:
                    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0, winreg.KEY_READ | view):
                        self.fail("Native installer tests require a clean disposable user")
                except FileNotFoundError:
                    pass
        setup_root = self.root / "new parent 中文" / "Setup space 中文"
        msi_root = self.root / "MSI space 中文"
        alternate = self.root / "must not relocate"
        products = []
        msiexec = Path(os.environ["SystemRoot"]) / "System32/msiexec.exe"
        def run(args, expected=0):
            print(f"Native fixture start: {args!a}", flush=True)
            result = subprocess.run(args, timeout=120, check=False)
            print(f"Native fixture exit {result.returncode}: {args!a}", flush=True)
            if expected is None:
                self.assertNotEqual(result.returncode, 0, ascii(args))
            else:
                self.assertEqual(result.returncode, expected, ascii(args))
        def msi_call(action, target, *args, expected=0):
            log = self.root / f"msiexec-{time.monotonic_ns()}.log"
            # MSI parses its own public-property assignment grammar. Quote the
            # value, not the whole KEY=value token (Python list2cmdline does the latter).
            cmdline = subprocess.list2cmdline([str(msiexec), action, str(target), "/qn", "/norestart", "/l*v", str(log)])
            for arg in args:
                key, value = str(arg).split("=", 1)
                self.assertEqual(key, "JANUSFOLDER")
                self.assertNotIn('"', value)
                cmdline += f' {key}="{value}"'
            try:
                run(cmdline, expected)
            except (AssertionError, subprocess.TimeoutExpired):
                if log.is_file():
                    data = log.read_bytes()
                    encoding = "utf-16" if data.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8"
                    tail = "\n".join(data.decode(encoding, errors="replace").splitlines()[-150:])
                    print(tail.encode("ascii", errors="backslashreplace").decode("ascii"), flush=True)
                else:
                    print(f"No Windows Installer log created: {str(log)!a}", flush=True)
                raise
        def setup_call(installer, target=None, expected=0):
            # NSIS requires its final /D= argument unquoted, even with spaces.
            args = f'"{installer}" /S' + (f" /D={target}" if target is not None else "")
            run(args, expected)
        def registered(key, view, root):
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0, winreg.KEY_READ | view) as handle:
                self.assertEqual(Path(winreg.QueryValueEx(handle, "InstallLocation")[0]).resolve(), root.resolve())
        def check_normalizer_without_payload():
            # The helper is extracted exactly from production, but the probe has
            # no installer payload, file writes, registry changes, or shortcuts.
            production = (build.PACKAGING / "windows.nsi").read_text("utf8")
            helper = "Function NormalizeDirectory" + production.split("Function NormalizeDirectory", 1)[1].split("FunctionEnd", 1)[0] + "FunctionEnd"
            script = self.root / "normalize.nsi"
            exe = self.root / "normalize.exe"
            cases = [
                (str(setup_root), str(setup_root)),
                (str(setup_root) + "\\", str(setup_root)),
                (str(self.root), str(self.root.resolve())),
                (setup_root.anchor, ""),
                ("relative\\folder", ""),
                ("C:drive-relative", ""),
                ("", ""),
            ]
            lines = ["Unicode true", '!include "FileFunc.nsh"', 'Name "Janus path probe"',
                     f'OutFile "{exe}"', 'RequestExecutionLevel user', 'SilentInstall silent', helper, "Section"]
            for index, (input_path, expected) in enumerate(cases):
                lines.extend([f'Push "{input_path}"', "Call NormalizeDirectory", "Pop $0",
                              f'StrCmp $0 "{expected}" next{index}', f"SetErrorLevel {90 + index}",
                              "Quit", f"next{index}:"])
            lines.extend(["SetErrorLevel 0", "SectionEnd"])
            script.write_text("\n".join(lines), encoding="utf-8")
            run(["makensis", "/INPUTCHARSET", "UTF8", "/V2", str(script)])
            run([str(exe), "/S"])
        check_normalizer_without_payload()
        def prepare(version):
            stage = self.root / version
            stage.mkdir()
            # Real installer/container, inert fixture executable (never launched).
            build.stage_executables(stage)
            (stage / "janus-ui.exe").write_bytes(version.encode())
            build.licenses(stage)
            build.stage_lua_examples(stage)
            setup = self.root / f"{version}-setup.exe"
            marker = stage / "janus-delivery-kind"
            marker.write_bytes(b"setup\n")
            run(["makensis", "/INPUTCHARSET", "UTF8", "/V2", f"/DSOURCE={stage}",
                 f"/DOUTPUT={setup}", "/DWITH_LUA", f"/DVERSION={version}",
                 f"/DNUMERIC={version}", f"/DICONFILE={build.ICON / 'app_icon.ico'}",
                 str(build.PACKAGING / "windows.nsi")])
            marker.write_bytes(b"msi\n")
            msi = self.root / f"{version}.msi"
            windows_msi.build_msi(stage, msi, version, True)
            products.append("{" + str(windows_msi.uuid5(windows_msi.MSI_NAMESPACE, f"product:{version}")) + "}")
            return setup, msi
        try:
            setup1, msi1 = prepare("0.0.1")
            setup2, msi2 = prepare("0.0.2")
            _, msi3 = prepare("0.0.3")
            setup_call(setup1, setup_root)
            msi_call("/i", msi1, f"JANUSFOLDER={msi_root}")
            registered(setup_key, winreg.KEY_WOW64_32KEY, setup_root)
            registered(msi_key, winreg.KEY_WOW64_64KEY, msi_root)
            for root in (setup_root, msi_root):
                self.assertEqual((root / "janus-ui.exe").read_bytes(), b"0.0.1")
                (root / "scripts/lua/preview-ping.lua").write_bytes(b"user edited")
                (root / "user-data.txt").write_bytes(b"preserve")
            setup_call(setup2, alternate, expected=2)
            msi_call("/i", msi2, f"JANUSFOLDER={alternate}", expected=None)
            self.assertFalse(alternate.exists())
            setup_call(setup2, setup_root)
            # A manually opened Setup also remembers its last install folder.
            setup_call(setup2)
            # Omit the directory explicitly to verify registry-based MSI upgrade.
            msi_call("/i", msi2)
            for root in (setup_root, msi_root):
                self.assertEqual((root / "janus-ui.exe").read_bytes(), b"0.0.2")
            registered(setup_key, winreg.KEY_WOW64_32KEY, setup_root)
            registered(msi_key, winreg.KEY_WOW64_64KEY, msi_root)
            # Match the automatic updater's explicit, quoted MSI property as
            # well as the preceding implicit-location major upgrade.
            msi_call("/i", msi3, f"JANUSFOLDER={msi_root}")
            self.assertEqual((msi_root / "janus-ui.exe").read_bytes(), b"0.0.3")
            registered(msi_key, winreg.KEY_WOW64_64KEY, msi_root)
            run(f'"{setup_root / "Uninstall.exe"}" /S _?={setup_root}')
            setup_call(setup1, msi_root, expected=5)
            self.assertEqual((msi_root / "janus-ui.exe").read_bytes(), b"0.0.3")
            msi_call("/x", products[-1])
            for root in (setup_root, msi_root):
                self.assertFalse((root / "janus-ui.exe").exists())
                self.assertEqual((root / "scripts/lua/preview-ping.lua").read_bytes(), b"user edited")
                self.assertEqual((root / "user-data.txt").read_bytes(), b"preserve")
            # Fresh MSI must also refuse the same directory once a Setup is
            # registered. Do this after the positive installation lifecycle so
            # a Windows Installer infrastructure failure cannot hide success.
            # _?= runs the test uninstaller in place for deterministic waiting;
            # that process cannot delete its own EXE. Use a genuinely new folder
            # instead of expecting the fresh-install guard to overwrite it.
            conflict_root = self.root / "new Setup conflict 中文"
            setup_call(setup1, conflict_root)
            try:
                msi_call("/i", msi2, f"JANUSFOLDER={conflict_root}", expected=None)
                self.assertEqual((conflict_root / "janus-ui.exe").read_bytes(), b"0.0.1")
                self.assertEqual((conflict_root / "janus-delivery-kind").read_bytes(), b"setup\n")
            finally:
                if (conflict_root / "Uninstall.exe").exists():
                    run(f'"{conflict_root / "Uninstall.exe"}" /S _?={conflict_root}')
        finally:
            # Only exact fixture products and the fixture uninstaller are used.
            for product in reversed(products):
                subprocess.run([str(msiexec), "/x", product, "/qn", "/norestart"], timeout=120, check=False)
            if (setup_root / "janus-delivery-kind").exists() and (setup_root / "Uninstall.exe").exists():
                subprocess.run(f'"{setup_root / "Uninstall.exe"}" /S _?={setup_root}', timeout=120, check=False)
        # This disposable runner continues with Rust tests and packaging. The
        # permanent sample components may remain registered, but no installed
        # Janus delivery marker/path may survive the fixture lifecycle.
        for view in (winreg.KEY_WOW64_32KEY, winreg.KEY_WOW64_64KEY):
            with self.assertRaises(FileNotFoundError):
                winreg.OpenKey(winreg.HKEY_CURRENT_USER, setup_key, 0, winreg.KEY_READ | view)
            try:
                with winreg.OpenKey(winreg.HKEY_CURRENT_USER, msi_key, 0, winreg.KEY_READ | view) as key:
                    for name in ("Shortcut", "InstallLocation"):
                        with self.assertRaises(FileNotFoundError):
                            winreg.QueryValueEx(key, name)
            except FileNotFoundError:
                pass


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
                self.assertIn(f"/DICONFILE={build.ICON / 'app_icon.ico'}", nsis.call_args.args[0])
                expected = [tmp / "Janus" / self.exe.name]
                if enabled:
                    expected.append(tmp / "Janus" / self.worker.name)
                self.assertEqual(signed, [*expected, installer])
                with zipfile.ZipFile(archive) as files:
                    self.assertEqual(files.read("Janus/janus-delivery-kind"), b"portable\n")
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

    def test_windows_msi_candle_uses_repository_icon(self):
        source = self.root / "msi payload"
        build.stage_executables(source)
        build.licenses(source)
        build.stage_lua_examples(source)
        (source / "janus-delivery-kind").write_bytes(b"msi\n")
        with patch.object(windows_msi, "wix_tool", side_effect=lambda name: name), \
                patch.object(windows_msi.subprocess, "run") as wix, \
                patch.object(windows_msi, "verify_payload"):
            windows_msi.build_msi(source, self.root / "janus.msi", "0.3.0", True)

        candle = wix.call_args_list[0].args[0]
        self.assertEqual(candle[0], "candle")
        icons = [Path(arg.removeprefix("-dIcon=")) for arg in candle
                 if isinstance(arg, str) and arg.startswith("-dIcon=")]
        self.assertEqual(icons, [build.ICON / "app_icon.ico"])
        self.assertTrue(icons[0].is_file())

    def test_windows_unsigned_exact_release_only(self):
        tag = dict(
            GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="tag", GITHUB_REF_NAME="v0.1.0",
            JANUS_WINDOWS_SIGNING="unsigned", JANUS_APPROVED_UNSIGNED_WINDOWS="true",
            JANUS_WITH_LUA="false",
            JANUS_REQUIRE_SIGNED_UPDATES="false",
            JANUS_UPDATE_MINISIGN_PUBLIC_KEY="",
        )
        with patch.object(build, "VERSION", "0.1.0"), patch.dict(os.environ, tag):
            self.assertIsNone(build.windows_signing())
            with patch.object(build.subprocess, "run") as native:
                archive, _ = build.windows(self.root / "first-release")
            native.assert_called_once()
            self.assertEqual(native.call_args.args[0][0], "makensis")
            with zipfile.ZipFile(archive) as files:
                self.assertEqual(files.read("Janus/janus-ui.exe"), b"ui")

        with patch.object(build, "VERSION", "0.2.0"), patch.dict(os.environ, {
            **tag, "GITHUB_REF_NAME": "v0.2.0",
        }):
            self.assertIsNone(build.windows_signing())

        for version, changes in [
            ("0.3.0", {"GITHUB_REF_NAME": "v0.3.0"}),
            ("0.3.1", {"GITHUB_REF_NAME": "v0.3.1"}),
            ("0.4.0", {"GITHUB_REF_NAME": "v0.4.0"}),
            ("0.3.0", {"GITHUB_REF_NAME": "v0.3.0-rc.1"}),
            ("0.3.0", {"GITHUB_REF_NAME": "v0.3.0", "JANUS_APPROVED_UNSIGNED_WINDOWS": "false"}),
            ("0.2.1", {"GITHUB_REF_NAME": "v0.2.1"}),
            ("0.2.0", {"GITHUB_REF_NAME": "v0.2.0-rc.1"}),

            ("0.1.1", {"GITHUB_REF_NAME": "v0.1.1"}),
            ("0.1.1", {}),
            ("0.1.0", {"GITHUB_REF_NAME": "v0.1.1"}),
            ("0.1.0", {"GITHUB_EVENT_NAME": "workflow_dispatch"}),
            ("0.1.0", {"JANUS_APPROVED_UNSIGNED_WINDOWS": "false"}),
            ("0.1.0", {"JANUS_WINDOWS_SIGNING": "development"}),
        ]:
            with self.subTest(version=version, changes=changes), \
                    patch.object(build, "VERSION", version), \
                    patch.dict(os.environ, {**tag, **changes}):
                with self.assertRaisesRegex(ValueError, "require trusted release signing"):
                    build.windows_signing()

    def test_windows_minisign_staging_requires_signed_exact_tag_and_public_key(self):
        # Canonical wire format; no private key is needed to stage artifacts.
        key = "RWQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
        env = dict(GITHUB_EVENT_NAME="push", GITHUB_REF_TYPE="tag", GITHUB_REF_NAME="v0.3.0",
                   JANUS_WINDOWS_SIGNING="minisign", JANUS_REQUIRE_SIGNED_UPDATES="true",
                   JANUS_UPDATE_MINISIGN_PUBLIC_KEY=key)
        with patch.object(build, "VERSION", "0.3.0"), patch.dict(os.environ, env):
            self.assertIsNone(build.windows_signing())
            for name, value in [
                ("GITHUB_EVENT_NAME", "workflow_dispatch"),
                ("GITHUB_REF_TYPE", "branch"),
                ("GITHUB_REF_NAME", "v0.4.0-other"),
                ("JANUS_REQUIRE_SIGNED_UPDATES", "false"),
                ("JANUS_UPDATE_MINISIGN_PUBLIC_KEY", ""),
            ]:
                with self.subTest(name=name), patch.dict(os.environ, {name: value}):
                    with self.assertRaises(ValueError):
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
        installer = (build.PACKAGING / "windows.nsi").read_text(encoding="utf8")
        self.assertEqual(re.findall(r'!insertmacro \$\{Action\} "([^"]+\.lua)"', installer),
                         list(build.LUA_EXAMPLES))
        self.assertRegex(installer, (
            r'SetOutPath "\$INSTDIR\\scripts\\lua"\s+SetOverwrite off\s+'
            r'!insertmacro LuaExamples InstallLuaSource\s+SetOverwrite lastused'
        ))
        uninstall = installer.split('Section "Uninstall"', 1)[1]
        self.assertNotRegex(uninstall, r'(?im)^\s*(?:!insertmacro LuaExamples|Delete.*\.lua|RMDir.*\\scripts)')
        self.assertNotRegex(uninstall, r'(?im)^\s*RMDir\s+/r')

    def test_windows_icon_source_keeps_the_product_dots_on_black(self):
        ns = {"svg": "http://www.w3.org/2000/svg"}
        shared = ET.parse(build.ICON / "app_icon.svg")
        windows = ET.parse(build.ICON / "app_icon_windows.svg")
        self.assertEqual(windows.getroot().attrib, shared.getroot().attrib)
        self.assertIsNone(shared.find("svg:rect", ns))
        plate = windows.find("svg:rect", ns)
        self.assertIsNotNone(plate)
        self.assertEqual(plate.attrib, {
            "width": "1024", "height": "1024", "rx": "184", "fill": "#000000",
        })
        self.assertEqual(
            [(group.attrib, [dot.attrib for dot in group.findall("svg:circle", ns)])
             for group in windows.findall("svg:g", ns)],
            [(group.attrib, [dot.attrib for dot in group.findall("svg:circle", ns)])
             for group in shared.findall("svg:g", ns)],
        )

    def test_product_icon_dimensions_and_windows_frame_formats(self):
        for size in (32, 64, 128, 1024):
            with self.subTest(png_size=size):
                data = (build.ICON / f"app_icon_{size}.png").read_bytes()
                self.assertEqual(data[:16], b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR")
                # 8-bit RGBA; the normalized master retains the supplied alpha.
                self.assertEqual(struct.unpack_from("!IIBB", data, 16), (size, size, 8, 6))
        ico = (build.ICON / "app_icon.ico").read_bytes()
        sizes = (16, 24, 32, 48, 64, 72, 96, 128, 256)
        self.assertEqual(struct.unpack_from("<HHH", ico), (0, 1, len(sizes)))
        next_offset = 6 + 16 * len(sizes)
        for i, size in enumerate(sizes):
            with self.subTest(ico_size=size):
                w, h, colors, zero, planes, bpp, length, offset = struct.unpack_from(
                    "<BBBBHHII", ico, 6 + 16 * i)
                self.assertEqual((w or 256, h or 256, colors, zero, planes, bpp),
                                 (size, size, 0, 0, 1, 32))
                self.assertEqual(offset, next_offset)
                next_offset += length
                frame = ico[offset:offset + length]
                self.assertEqual(len(frame), length)
                if size == 256:
                    self.assertEqual(frame[:8], b"\x89PNG\r\n\x1a\n")
                    self.assertEqual(struct.unpack_from("!II", frame, 16), (size, size))
                else:
                    self.assertEqual(struct.unpack_from("<IiiHH", frame), (40, size, size * 2, 1, 32))
                    # DIB pixels are bottom-up BGRA. A clear rounded corner, a
                    # solid black area away from the dots, and original pink
                    # at a matrix-dot center distinguish the Windows design.
                    corner = 40 + 4 * size * (size - 1)
                    background = 40 + 4 * (size * (size // 2) + size // 8)
                    # At 16 px the first pixel grazes the corner curve.
                    if size == 16:
                        self.assertLess(frame[corner + 3], 32)
                    else:
                        self.assertEqual(frame[corner + 3], 0)
                    self.assertEqual(frame[background:background + 4], b"\x00\x00\x00\xff")
                    if size >= 24:
                        x, y = 382 * size // 1024, 264 * size // 1024
                        dot = 40 + 4 * (size * (size - 1 - y) + x)
                        self.assertEqual(frame[dot:dot + 4], b"\x73\x4d\xff\xff")
        self.assertEqual(next_offset, len(ico))

    def test_native_payload_staging_and_portable_examples(self):
        binary = self.root / "janus-ui"
        binary.write_bytes(b"ui")
        binary.with_name("janus-automation-lua").write_bytes(b"worker")
        expected = set(build.LUA_EXAMPLES)

        def names(path):
            return {item.name for item in path.glob("*.lua")}

        mac_icon_inputs = []

        def native_tool(*cmd, cwd=None):
            match cmd:
                case ["sips", "-Z", pixels, source, "--out", destination]:
                    mac_icon_inputs.append((pixels, source, destination.name))
                case ["iconutil", "-c", "icns", _, "-o", destination]:
                    destination.write_bytes(b"fake-icns")
                case ["ditto", "-c", "-k", "--keepParent", app, archive]:
                    with zipfile.ZipFile(archive, "w") as out:
                        for item in app.rglob("*"):
                            if item.is_file():
                                out.write(item, item.relative_to(app.parent).as_posix())
                case ["pkgutil", "--expand-full", _, destination]:
                    destination.mkdir()
                    (destination / "Distribution").write_bytes((stage / "Distribution.xml").read_bytes())
                    for item in (stage / "Janus.app").rglob("*"):
                        if item.is_file():
                            final = destination / "Janus-component.pkg/Payload" / item.relative_to(stage)
                            final.parent.mkdir(parents=True, exist_ok=True)
                            final.write_bytes(item.read_bytes())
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
                    mac_icon_inputs.clear()
                    archive, _ = build.macos(stage)
                    examples = stage / "Janus.app/Contents/Resources/scripts/lua"
                    self.assertEqual(names(examples), expected)
                    self.assertEqual(mac_icon_inputs, [
                        (str(size * scale), build.ICON / "app_icon_1024.png",
                         f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png")
                        for size in (16, 32, 128, 256, 512)
                        for scale in (1, 2)
                    ])
                    with zipfile.ZipFile(archive) as payload:
                        self.assertIn("Janus.app/Contents/Resources/Janus.icns", payload.namelist())
                        self.assertTrue(all(f"Janus.app/Contents/Resources/scripts/lua/{name}"
                                            in payload.namelist() for name in expected))

                    stage = self.root / f"linux-{enabled}"
                    archive, _ = build.linux(stage)
                    icons = stage / "pkg/usr/share/icons/hicolor/128x128/apps"
                    self.assertEqual((icons / "janus-ui.png").read_bytes(),
                                     (build.ICON / "app_icon_128.png").read_bytes())
                    self.assertIn("\nIcon=janus-ui\n", (stage / "pkg/usr/share/applications/janus-ui.desktop")
                                  .read_text(encoding="utf8"))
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
