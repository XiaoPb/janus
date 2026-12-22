"""Build a separate per-user Windows Installer package with the staged Janus payload."""

import hashlib
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path
from uuid import UUID, uuid5
from xml.etree import ElementTree as ET

PACKAGING = Path(__file__).resolve().parent
WIX_NS = "http://schemas.microsoft.com/wix/2006/wi"
MSI_NAMESPACE = UUID("e187f863-8549-41e9-a76d-891161c83ef4")
REGISTRY = r"Software\XiaoPb\JanusMsi\Components"


def wix_tool(name):
    # Hosted Windows images already have WiX 3.14 but not always on PATH.
    roots = [
        Path(os.environ["WIX"]) / "bin" if os.getenv("WIX") else None,
        Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)"))
        / "WiX Toolset v3.14" / "bin",
    ]
    for root in roots:
        if root is not None and (tool := root / f"{name}.exe").is_file():
            return str(tool)
    if tool := shutil.which(f"{name}.exe"):
        return tool
    raise ValueError(f"Install WiX Toolset 3.14 ({name}.exe not found)")


def payload_files(source, with_lua):
    paths = [Path(name) for name in ("janus-ui.exe", "LICENSE", "Tabler-LICENSE", "Lucide-LICENSE", "Minisign-Verify-LICENSE", "janus-delivery-kind")]
    if with_lua:
        paths.extend(Path(name) for name in ("janus-automation-lua.exe", "Lua-LICENSE"))
    scripts = source / "scripts/lua"
    if scripts.is_symlink() or not scripts.is_dir():
        raise ValueError("Missing or invalid staged Lua samples")
    samples = sorted(scripts.iterdir())
    if not samples:
        raise ValueError("No staged Lua samples")
    for sample in samples:
        if not re.fullmatch(r"[A-Za-z0-9_-]+\.lua", sample.name):
            raise ValueError(f"Unexpected staged Lua sample name: {sample.name}")
        paths.append(sample.relative_to(source))
    for path in paths:
        file = source / path
        if file.is_symlink() or not file.is_file() or not file.stat().st_size:
            raise ValueError(f"Missing or invalid staged MSI payload: {path}")
    return paths


def write_payload(output, paths):
    include = ET.Element("Include", xmlns=WIX_NS)
    fragment = ET.SubElement(include, "Fragment")
    group = ET.SubElement(fragment, "ComponentGroup", Id="StagedPayload")
    for path in paths:
        guid = uuid5(MSI_NAMESPACE, path.as_posix())
        component = "C" + guid.hex
        is_sample = path.suffix == ".lua"
        item = ET.SubElement(
            group, "Component", Id=component,
            Directory="LuaFolder" if is_sample else "JANUSFOLDER",
            Guid=str(guid), Win64="yes",
        )
        if is_sample:
            # Lua may have been edited in place when the installation is the
            # storage root. Don't overwrite an installed example or delete it.
            item.set("Permanent", "yes")
            item.set("NeverOverwrite", "yes")
        ET.SubElement(item, "File", Id="F" + guid.hex, Name=path.name,
                      Source=f"$(var.Source)\\{path}")
        ET.SubElement(item, "RegistryValue", Root="HKCU", Key=REGISTRY,
                      Name=component, Type="integer", Value="1", KeyPath="yes")
    # MSI removes only empty folders. Never add wildcard RemoveFile rows.
    for folder in ("LuaFolder", "ScriptsFolder", "JANUSFOLDER"):
        item = ET.SubElement(group, "Component", Id=f"Cleanup{folder}",
                             Directory=folder, Win64="yes",
                             Guid=str(uuid5(MSI_NAMESPACE, f"folder:{folder}")))
        ET.SubElement(item, "RemoveFolder", Id=f"Remove{folder}", On="uninstall")
        ET.SubElement(item, "RegistryValue", Root="HKCU", Key=REGISTRY,
                      Name=f"Cleanup{folder}", Type="integer", Value="1", KeyPath="yes")
    ET.ElementTree(include).write(output, encoding="utf-8", xml_declaration=True)


def fingerprint(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def verify_payload(decompiled, extracted, source, paths):
    tree = ET.parse(decompiled)
    ns = {"w": WIX_NS}
    file_rows = tree.findall(".//w:File", ns)
    if len(file_rows) != len(paths):
        raise ValueError("Unexpected Windows MSI file manifest")
    for path in paths:
        directory = "LuaFolder" if path.suffix == ".lua" else "JANUSFOLDER"
        file_id = "F" + uuid5(MSI_NAMESPACE, path.as_posix()).hex
        rows = tree.findall(
            f".//w:Directory[@Id='{directory}']/w:Component/w:File[@Id='{file_id}']", ns,
        )
        if len(rows) != 1 or rows[0].get("Name") != path.name:
            raise ValueError(f"Missing or misplaced Windows MSI payload: {path}")
        if fingerprint(source / path) != fingerprint(extracted / "File" / file_id):
            raise ValueError(f"Altered Windows MSI payload: {path}")


def write_license_rtf(path, license_file):
    # WiX's default EULA is placeholder text. Render the actual repository
    # license into an RTF document for the standard InstallDir dialog.
    license_text = license_file.read_text("utf8")
    escaped = license_text.replace("\\", "\\\\").replace("{", "\\{").replace("}", "\\}")
    path.write_text(r"{\rtf1\ansi\deff0{\fonttbl{\f0 Consolas;}}\f0\fs18 "
                    + escaped.replace("\n", r"\par " + "\n") + "}", encoding="ascii")


def build_msi(source: Path, installer: Path, version: str, with_lua: bool) -> None:
    """Compile with WiX and compare the extracted cabinet against the staged files."""
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9.-]+)?", version):
        raise ValueError(f"Unsupported Windows Installer version: {version}")
    numeric = version.split("-", 1)[0]
    if any(int(part) > limit for part, limit in zip(numeric.split("."), (255, 255, 65535))):
        raise ValueError(f"Windows Installer version out of range: {numeric}")
    source, installer = source.resolve(), installer.resolve()
    paths = payload_files(source, with_lua)
    icon = PACKAGING.parents[1] / "assets/icons/app_icon.ico"
    if not icon.is_file():
        raise ValueError(f"Missing Windows MSI icon: {icon}")
    with tempfile.TemporaryDirectory(dir=source.parent, prefix="janus-msi-") as work:
        work = Path(work)
        obj = work / "Janus.wixobj"
        payload = work / "payload.wxi"
        write_payload(payload, paths)
        license_rtf = work / "License.rtf"
        write_license_rtf(license_rtf, PACKAGING.parents[1] / "LICENSE")
        product = uuid5(MSI_NAMESPACE, f"product:{version}")
        subprocess.run([
            wix_tool("candle"), "-nologo", "-arch", "x64", "-wx",
            f"-dVersion={numeric}", f"-dProductCode={product}", f"-dSource={source}",
            f"-dIcon={icon}", f"-dPayload={payload}", "-out", obj, PACKAGING / "windows-msi.wxs",
        ], check=True)
        subprocess.run([
            # ICE91 warns about fixed per-user paths in hypothetical per-machine
            # installs. This package is intentionally per-user only.
            wix_tool("light"), "-nologo", "-wx", "-ext", "WixUIExtension", f"-dWixUILicenseRtf={license_rtf}", "-sice:ICE91", "-spdb", "-out", installer, obj,
        ], check=True)
        extracted = work / "extract"
        decompiled = work / "verified.wxs"
        subprocess.run([
            wix_tool("dark"), "-nologo", "-x", extracted, "-o", decompiled, installer,
        ], check=True)
        verify_payload(decompiled, extracted, source, paths)
