"""Build and verify the Lightroom plug-in shipped inside each application package."""

import argparse
import hashlib
import json
from pathlib import Path
import re

BUNDLE = "Antitone.lrplugin"
FILES = (
    "Bridge.lua",
    "Config.lua",
    "Edit.lua",
    "Info.lua",
    "Metadata.lua",
    "PluginInfo.lua",
    "Projects.lua",
    "Launch.ps1",
    "OpenSavedProject.lua",
    "Protocol.lua",
    "Run.lua",
    "json.lua",
)


def version_table(version: str) -> str:
    major, minor, patch = map(int, version.split("-", 1)[0].split("+", 1)[0].split("."))
    return f"VERSION = {{ major = {major}, minor = {minor}, revision = {patch} }}"


def transport_version(source: bytes) -> int:
    declared = re.fullmatch(rb"\s*return\s+(\d+)\s*", source)
    if not declared:
        raise ValueError("Invalid plug-in transport protocol")
    return int(declared[1])


def package_plugin(root: Path, output: Path, version: str) -> Path:
    source = root / "integrations/lightroom" / BUNDLE
    payload = {name: (source / name).read_bytes() for name in FILES}
    info, count = re.subn(
        r"VERSION\s*=\s*\{[^}]+\}", version_table(version), payload["Info.lua"].decode()
    )
    if count != 1:
        raise ValueError("Expected one plug-in version table")
    payload["Info.lua"] = info.encode()
    payload["LICENSE"] = (root / "LICENSE").read_bytes()
    manifest = {
        "version": version,
        "protocol": transport_version(payload["Protocol.lua"]),
        "sha256": {name: hashlib.sha256(data).hexdigest() for name, data in payload.items()},
    }
    payload["package.json"] = (json.dumps(manifest, indent=2) + "\n").encode()
    bundle = output / BUNDLE
    bundle.mkdir()
    for name, data in payload.items():
        (bundle / name).write_bytes(data)
    return bundle


def verify_plugin(output: Path, version: str, protocol: int) -> None:
    bundle = output / BUNDLE
    expected = {*FILES, "LICENSE", "package.json"}
    if {path.name for path in bundle.iterdir()} != expected:
        raise ValueError("Unexpected or missing plug-in files")
    manifest = json.loads((bundle / "package.json").read_bytes())
    if manifest["version"] != version or manifest["protocol"] != protocol:
        raise ValueError("Plug-in and application versions do not match")
    if set(manifest["sha256"]) != {*FILES, "LICENSE"}:
        raise ValueError("Incomplete plug-in checksum inventory")
    for name, digest in manifest["sha256"].items():
        if hashlib.sha256((bundle / name).read_bytes()).hexdigest() != digest:
            raise ValueError(f"Plug-in checksum mismatch: {name}")
    if transport_version((bundle / "Protocol.lua").read_bytes()) != protocol:
        raise ValueError("Plug-in transport protocol does not match application")
    if version_table(version) not in (bundle / "Info.lua").read_text(encoding="utf-8"):
        raise ValueError("Incorrect Plug-in Manager version")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("version")
    parser.add_argument("--verify-protocol", type=int)
    args = parser.parse_args()
    if args.verify_protocol is None:
        package_plugin(Path(__file__).resolve().parents[1], args.output, args.version)
    else:
        verify_plugin(args.output, args.version, args.verify_protocol)
