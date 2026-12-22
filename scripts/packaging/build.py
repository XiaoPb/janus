"""Package only the release executable and explicit public assets, never user data."""
import filecmp
import hashlib
import os
import platform
import plistlib
import re
import shutil
import subprocess
import tempfile
import tomllib
import zipfile
import xml.etree.ElementTree as ET
from pathlib import Path

PACKAGING = Path(__file__).resolve().parent
ROOT = PACKAGING.parents[1]
OUT = ROOT / "target/packages"
ICON = ROOT / "assets/icons"
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text("utf8"))["workspace"]["package"]["version"]
NUMERIC = VERSION.split("-")[0]
SYSTEM = platform.system()
ARCH = {"amd64": "x86_64", "arm64": "aarch64"}.get(platform.machine().lower(), platform.machine().lower())
STEM = f"janus-{VERSION}-{SYSTEM.lower().replace('darwin', 'macos')}-{ARCH}"
BINARY = ROOT / "target/release" / ("janus-ui.exe" if SYSTEM == "Windows" else "janus-ui")

# Public source files only. Include them even in core-only packages, where they
# are readable but cannot execute without a separately installed Lua worker.
LUA_EXAMPLES = (
    "preview-ping.lua",
    "preview-parameters.lua",
    "preview-binary.lua",
    "preview-encoding.lua",
    "device-wait-any.lua",
    "device-protocol-frame.lua",
    "device-tcp-accept.lua",
)



def run(*cmd, cwd=None):
    return subprocess.run(cmd, cwd=cwd, check=True, text=True, stdout=subprocess.PIPE).stdout


def put(src, dst):
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)


def with_lua():
    flag = os.getenv("JANUS_WITH_LUA", "false")
    if flag not in {"true", "false"}:
        raise ValueError("JANUS_WITH_LUA must be true or false")
    return flag == "true"


def expanded_formats():
    flag = os.getenv("JANUS_EXPANDED_PACKAGES", "false")
    if flag not in {"true", "false"}:
        raise ValueError("JANUS_EXPANDED_PACKAGES must be true or false")
    return flag == "true"


def stage_executables(dst, sign=None):
    sources = [BINARY]
    if with_lua():
        sources.append(BINARY.with_name("janus-automation-lua" + BINARY.suffix))
    for src in sources:
        if src.is_symlink() or not src.is_file() or not src.stat().st_size:
            raise ValueError(f"Missing or invalid release executable: {src}")
    staged = []
    for src in sources:
        exe = dst / src.name
        put(src, exe)
        if sign:
            sign(exe)
        staged.append(exe)
    return staged


def stage_lua_examples(dst):
    source = ROOT / "crates/janus-tools/assets/automation"
    staged = []
    for name in LUA_EXAMPLES:
        src = source / name
        if src.is_symlink() or not src.is_file() or not src.stat().st_size:
            raise ValueError(f"Missing or invalid Lua source example: {name}")
        dest = dst / "scripts/lua" / name
        put(src, dest)
        staged.append(dest)
    return staged


def expect_zip_files(archive, expected):
    with zipfile.ZipFile(archive) as z:
        if z.testzip() or not set(expected).issubset(z.namelist()):
            raise ValueError("Invalid portable ZIP")


def licenses(dst):
    if with_lua():
        put(PACKAGING / "Lua-LICENSE", dst / "Lua-LICENSE")
    put(ROOT / "LICENSE", dst / "LICENSE")
    put(PACKAGING / "Minisign-Verify-LICENSE", dst / "Minisign-Verify-LICENSE")
    put(ICON / "tabler/LICENSE", dst / "Tabler-LICENSE")
    put(ICON / "lucide/LICENSE", dst / "Lucide-LICENSE")


def unsigned_windows_tag_allowed():
    """Only exact release tags with explicit approval."""
    from publish_release import LEGACY_UNSIGNED_TAGS

    return (
        f"v{VERSION}" in LEGACY_UNSIGNED_TAGS
        and os.getenv("GITHUB_EVENT_NAME") == "push"
        and os.getenv("GITHUB_REF_TYPE") == "tag"
        and os.getenv("GITHUB_REF_NAME") == f"v{VERSION}"
    )


def windows_signing():
    mode = os.getenv("JANUS_WINDOWS_SIGNING", "unsigned")
    if mode not in {"unsigned", "development", "release", "minisign"}:
        raise ValueError("Invalid JANUS_WINDOWS_SIGNING")
    if mode == "minisign":
        from release_minisign import public_key

        if (os.getenv("GITHUB_EVENT_NAME") != "push"
                or os.getenv("GITHUB_REF_TYPE") != "tag"
                or os.getenv("GITHUB_REF_NAME") != f"v{VERSION}"
                or unsigned_windows_tag_allowed()
                or os.getenv("JANUS_REQUIRE_SIGNED_UPDATES") != "true"):
            raise ValueError("Windows Minisign staging requires an exact signed GitHub release tag")
        public_key(os.getenv("JANUS_UPDATE_MINISIGN_PUBLIC_KEY", ""))
        # Authenticode is separate. The protected CI job must sign the manifest
        # after all three package jobs finish, before publication.
        return None
    if os.getenv("GITHUB_REF_TYPE") == "tag" and mode != "release":
        allowed = (mode == "unsigned"
                   and os.getenv("JANUS_APPROVED_UNSIGNED_WINDOWS") == "true"
                   and unsigned_windows_tag_allowed())
        if not allowed:
            raise ValueError("Windows version-tag packages require trusted release signing or protected Minisign staging")
    if mode == "unsigned":
        return None
    thumbprint = os.getenv("JANUS_WINDOWS_SIGNING_THUMBPRINT", "")
    if not re.fullmatch(r"[0-9a-fA-F]{40}", thumbprint):
        raise ValueError("Set JANUS_WINDOWS_SIGNING_THUMBPRINT to a certificate in CurrentUser/My")
    cmd = ["pwsh", "-NoProfile", "-File", PACKAGING / "sign-windows.ps1"]
    options = ["-Thumbprint", thumbprint]
    if mode == "development":
        options.append("-Development")
    else:
        timestamp = os.getenv("JANUS_WINDOWS_TIMESTAMP_URL", "")
        if not timestamp.startswith("https://"):
            raise ValueError("Set JANUS_WINDOWS_TIMESTAMP_URL to an HTTPS timestamp authority")
        options.extend(["-TimestampServer", timestamp])
    return lambda artifact: subprocess.run([*cmd, "-Path", artifact, *options], check=True)


def windows(tmp):
    sign = windows_signing()
    source = tmp / "Janus"
    staged = stage_executables(source, sign)
    licenses(source)
    examples = stage_lua_examples(source)
    (source / "janus-delivery-kind").write_bytes(b"portable\n")
    archive = OUT / f"{STEM}-portable.zip"
    shutil.make_archive(str(archive.with_suffix("")), "zip", tmp, "Janus")
    expect_zip_files(archive, [path.relative_to(tmp).as_posix() for path in [*staged, *examples, source / "janus-delivery-kind"]])
    (source / "janus-delivery-kind").write_bytes(b"setup\n")
    installer = OUT / f"{STEM}-setup.exe"
    subprocess.run(["makensis", "/INPUTCHARSET", "UTF8", "/V2", f"/DSOURCE={source}", f"/DOUTPUT={installer}",
                    *(["/DWITH_LUA"] if with_lua() else []), f"/DVERSION={VERSION}", f"/DNUMERIC={NUMERIC}",
                    f"/DICONFILE={ICON / 'app_icon.ico'}", PACKAGING / "windows.nsi"], check=True)
    if sign:
        sign(installer)
    artifacts = [archive, installer]
    if expanded_formats():
        from windows_msi import build_msi
        (source / "janus-delivery-kind").write_bytes(b"msi\n")
        msi = OUT / f"{STEM}.msi"
        build_msi(source, msi, VERSION, with_lua())
        if sign:
            sign(msi)
        artifacts.append(msi)
    return tuple(artifacts)


def dmg_capacity_mib(source):
    """Conservative image capacity; never follow the Applications shortcut."""
    payload = 0
    entries = 1
    for folder, dirs, files in os.walk(source, followlinks=False):
        entries += len(dirs) + len(files)
        for name in files:
            payload += (Path(folder) / name).lstat().st_size
    # Account for incompressible data, allocation rounding, directory metadata,
    # and filesystem/journal overhead instead of hdiutil's automatic estimate.
    mib = 1024 * 1024
    required = (payload * 5 + 3) // 4 + entries * 16 * 1024 + 64 * mib
    return max(128, (required + mib - 1) // mib)


def report_dmg_space(source, image, capacity_mib):
    print(f"DMG requested volume capacity: {capacity_mib} MiB", flush=True)
    for label, path in (("source", source), ("output", image.parent),
                        ("temporary", Path(tempfile.gettempdir()))):
        usage = shutil.disk_usage(path)
        print(f"DMG {label} filesystem free: {usage.free // (1024 * 1024)} MiB "
              f"(total: {usage.total // (1024 * 1024)} MiB)", flush=True)


def macos_dmg(tmp, app):
    source = tmp / "dmg-source"
    source.mkdir()
    run("ditto", app, source / app.name)
    (source / "Applications").symlink_to("/Applications")
    image = OUT / f"{STEM}.dmg"
    capacity = dmg_capacity_mib(source)
    report_dmg_space(source, image, capacity)
    try:
        run("hdiutil", "create", "-ov", "-format", "UDZO", "-volname", "Janus",
            "-size", f"{capacity}m", "-srcfolder", source, image)
    except subprocess.CalledProcessError:
        report_dmg_space(source, image, capacity)
        raise
    run("hdiutil", "verify", image)
    mount = tmp / "dmg-mount"
    mount.mkdir()
    run("hdiutil", "attach", "-readonly", "-nobrowse", "-mountpoint", mount, image)
    try:
        run("codesign", "--verify", "--strict", mount / app.name)
        if (mount / "Applications").readlink() != Path("/Applications"):
            raise ValueError("Missing Applications shortcut in Janus disk image")
    finally:
        run("hdiutil", "detach", mount)
    return image


def macos_distribution(path, bundle_id, component_name):
    # The native Installer customization panel supports a destination per choice.
    # A component-only PKG does not provide that UI.
    root = ET.Element("installer-gui-script", minSpecVersion="2")
    ET.SubElement(root, "title").text = "Janus"
    ET.SubElement(root, "options", customize="always", **{"require-scripts": "false"})
    outline = ET.SubElement(root, "choices-outline")
    ET.SubElement(outline, "line", choice="janus")
    choice = ET.SubElement(root, "choice", id="janus", title="Janus",
                           description="Janus desktop application", customLocation="/Applications",
                           customLocationAllowAlternateVolumes="true")
    ET.SubElement(choice, "pkg-ref", id=bundle_id)
    ET.SubElement(root, "pkg-ref", id=bundle_id, version=NUMERIC).text = component_name
    ET.ElementTree(root).write(path, encoding="utf-8", xml_declaration=True)


def verify_macos_distribution(distribution, bundle_id):
    root = ET.parse(distribution).getroot()
    choice = root.find("choice[@id='janus']")
    options = root.find("options")
    if (choice is None or options is None or choice.get("customLocation") != "/Applications"
            or choice.get("customLocationAllowAlternateVolumes") != "true"
            or choice.find(f"pkg-ref[@id='{bundle_id}']") is None
            or options.get("customize") != "always"):
        raise ValueError("Missing macOS Installer location customization")


def macos(tmp):
    app = tmp / "Janus.app"
    contents = app / "Contents"
    resources = contents / "Resources"
    staged = stage_executables(contents / "MacOS")
    licenses(resources)
    examples = stage_lua_examples(resources)
    iconset = tmp / "Janus.iconset"
    iconset.mkdir()
    # Let iconutil consume the standard iconset names. Start at the actual
    # maximum resolution so 512px and Retina icons are not enlarged from 128px.
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            suffix = "@2x" if scale == 2 else ""
            run("sips", "-Z", str(size * scale), ICON / "app_icon_1024.png", "--out",
                iconset / f"icon_{size}x{size}{suffix}.png")
    run("iconutil", "-c", "icns", iconset, "-o", resources / "Janus.icns")
    bundle_id = "io.github.xiaopb.janus"
    info = dict(CFBundleIdentifier=bundle_id, CFBundleName="Janus", CFBundleExecutable="janus-ui",
                CFBundleIconFile="Janus.icns", CFBundlePackageType="APPL", CFBundleVersion=NUMERIC,
                CFBundleShortVersionString=NUMERIC, NSHighResolutionCapable=True,
                NSBluetoothAlwaysUsageDescription="Connect to Bluetooth devices selected in Janus.",
                NSBluetoothPeripheralUsageDescription="Connect to Bluetooth devices selected in Janus.")
    (contents / "Info.plist").write_bytes(plistlib.dumps(info))
    run("plutil", "-lint", contents / "Info.plist")
    for helper in staged[1:]:
        run("codesign", "--force", "--sign", "-", helper)
        run("codesign", "--verify", "--strict", helper)
    run("codesign", "--force", "--sign", "-", app)
    run("codesign", "--verify", "--strict", app)
    archive = OUT / f"{STEM}-portable.zip"
    installer = OUT / f"{STEM}.pkg"
    run("ditto", "-c", "-k", "--keepParent", app, archive)
    expect_zip_files(archive, [path.relative_to(tmp).as_posix() for path in [*staged, *examples]])
    component = tmp / "Janus-component.pkg"
    distribution = tmp / "Distribution.xml"
    macos_distribution(distribution, bundle_id, component.name)
    run("pkgbuild", "--component", app, "--identifier", bundle_id, "--version", NUMERIC,
        "--install-location", "/Applications", component)
    payload = run("pkgutil", "--payload-files", component)
    if any(path.relative_to(tmp).as_posix() not in payload for path in [*staged, *examples]):
        raise ValueError("Missing executable or Lua source example in PKG")
    run("productbuild", "--distribution", distribution, "--package-path", tmp, installer)
    expanded = tmp / "verified-pkg"
    run("pkgutil", "--expand-full", installer, expanded)
    verify_macos_distribution(expanded / "Distribution", bundle_id)
    # Verify the final product archive, not merely its input component.
    for path in [*staged, *examples]:
        final = expanded / component.name / "Payload" / path.relative_to(tmp)
        if not final.is_file() or not filecmp.cmp(path, final, shallow=False):
            raise ValueError(f"Missing or changed product PKG payload: {path.name}")
    return (archive, installer, macos_dmg(tmp, app)) if expanded_formats() else (archive, installer)


def linux_appimage(tmp, portable, files, desktop):
    if ARCH != "x86_64":
        raise ValueError("The pinned AppImage tools currently support only Linux x64")
    appdir = tmp / "Janus.AppDir"
    appdir.mkdir()
    for path in portable.rglob("*"):
        if path.is_file():
            put(path, appdir / "usr/bin" / path.relative_to(portable))
    put(desktop, appdir / "janus-ui.desktop")
    put(ICON / "app_icon_128.png", appdir / "janus-ui.png")
    launch = appdir / "AppRun"
    launch.write_text(
        '#!/bin/sh\nroot="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)" || exit 1\n'
        'exec "$root/usr/bin/janus-ui" "$@"\n', encoding="utf8", newline="\n")
    launch.chmod(0o755)
    tool = Path(os.environ["JANUS_APPIMAGETOOL"]).resolve(strict=True)
    runtime = Path(os.environ["JANUS_APPIMAGE_RUNTIME"]).resolve(strict=True)
    image = OUT / f"{STEM}.AppImage"
    run("env", f"ARCH={ARCH}", tool, "--appimage-extract-and-run", "--runtime-file", runtime,
        appdir, image)
    run(image, "--appimage-extract", cwd=tmp)
    extracted = tmp / "squashfs-root"
    for name in ("AppRun", "janus-ui.desktop", "janus-ui.png"):
        copy = extracted / name
        if not copy.is_file() or not filecmp.cmp(appdir / name, copy, shallow=False):
            raise ValueError(f"Missing or changed AppImage metadata: {name}")
    if not (extracted / "AppRun").stat().st_mode & 0o111:
        raise ValueError("AppImage launcher is not executable")
    for path in files:
        copy = extracted / "usr/bin" / path.relative_to(portable)
        if not copy.is_file() or not filecmp.cmp(path, copy, shallow=False):
            raise ValueError(f"Missing or changed AppImage payload: {path.name}")
    return image


def linux(tmp):
    portable = tmp / "Janus"
    files = stage_executables(portable)
    licenses(portable)
    files.extend(stage_lua_examples(portable))
    archive = OUT / f"{STEM}-portable.tar.gz"
    run("tar", "-czf", archive, "-C", tmp, "Janus")
    members = run("tar", "-tzf", archive).splitlines()
    if any(path.relative_to(tmp).as_posix() not in members for path in files):
        raise ValueError("Missing executable or Lua source example in portable archive")
    root = tmp / "pkg"
    staged = stage_executables(root / "usr/bin")
    licenses(root / "usr/share/doc/janus-ui")
    examples = stage_lua_examples(root / "usr/share/janus")
    put(ICON / "app_icon_128.png", root / "usr/share/icons/hicolor/128x128/apps/janus-ui.png")
    desktop = root / "usr/share/applications/janus-ui.desktop"
    desktop.parent.mkdir(parents=True)
    desktop.write_text("[Desktop Entry]\nType=Application\nName=Janus\nExec=janus-ui\n"
                       "Icon=janus-ui\nTerminal=false\nCategories=Development;\n")
    (tmp / "debian").mkdir()
    (tmp / "debian/control").write_text("Source: janus-ui\n\nPackage: janus-ui\nArchitecture: any\n")
    deps = run("dpkg-shlibdeps", "-O", *("-e" + str(exe) for exe in staged), cwd=tmp).strip().removeprefix("shlibs:Depends=")
    if not deps or "\n" in deps:
        raise ValueError("Invalid Debian dependency list")
    (root / "DEBIAN").mkdir()
    (root / "DEBIAN/control").write_text(
        f"Package: janus-ui\nVersion: {VERSION.replace('-', '~', 1)}\n"
        f"Architecture: {run('dpkg', '--print-architecture').strip()}\n"
        "Maintainer: XiaoPb <XiaoPb@users.noreply.github.com>\n"
        f"Depends: {deps}, libvulkan1, libxkbcommon0, libwayland-client0\n"
        "Description: Janus device communication and plotting tool\n")
    installer = OUT / f"{STEM}.deb"
    run("dpkg-deb", "--root-owner-group", "--build", root, installer)
    payload = run("dpkg-deb", "--contents", installer)
    if any(f"./{path.relative_to(root).as_posix()}" not in payload for path in [*staged, *examples]):
        raise ValueError("Missing executable or Lua source example in DEB")
    if expanded_formats():
        return archive, installer, linux_appimage(tmp, portable, files, desktop)
    return archive, installer


if __name__ == "__main__":
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", VERSION):
        raise ValueError("Unsupported package version")
    if os.getenv("GITHUB_REF_TYPE") == "tag" and os.getenv("GITHUB_REF_NAME") != f"v{VERSION}":
        raise ValueError("Release tag must match workspace version")
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        files = {"Windows": windows, "Darwin": macos, "Linux": linux}[SYSTEM](Path(temp))
    checksums = []
    for path in files:
        if not path.stat().st_size:
            raise ValueError(f"Empty artifact: {path}")
        with path.open("rb") as f:
            checksums.append(f"{hashlib.file_digest(f, 'sha256').hexdigest()}  {path.name}\n")
    (OUT / f"{STEM}-SHA256SUMS").write_text("".join(checksums), encoding="ascii", newline="\n")
    print("".join(checksums))
