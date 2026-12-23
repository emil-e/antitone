#!/usr/bin/env python3
"""Validate a release tag and assemble verified platform ZIPs and source links."""

import argparse
import hashlib
from pathlib import Path
import shutil
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[1]
PACKAGES = ("Antitone-macos-arm64.zip", "Antitone-windows-x64.zip")


def source_index(root: Path, source_url: str) -> str:
    def pinned_sources(path: str) -> dict[str, str]:
        return dict(line.split("=", 1) for line in (root / path).read_text().splitlines())

    rawspeed = pinned_sources("crates/raw/native/rawspeed/pins.txt")
    native_sources = (
        (
            "LibRaw (the checkout includes Antitone's patch)",
            pinned_sources("crates/raw/native/libraw/source.txt")["url"],
        ),
        ("RawSpeed", rawspeed["url"]),
        ("pugixml", rawspeed["pugixml_url"]),
        ("LLVM OpenMP", pinned_sources("native/openmp/pins.txt")["url"]),
    )
    lines = [
        "# Antitone source and rebuilding",
        "",
        f"- [Exact Antitone source for this release]({source_url}), "
        "including the Adobe DNG SDK source subset, patches and build scripts.",
        f"- [Build from source]({source_url}/docs/build-and-run.md#build-and-run)",
        f"- [Rebuild with modified RAW libraries]({source_url}/docs/build-and-run.md#rebuild-with-modified-raw-libraries)",
        "",
        "## Native source downloads",
        "",
        *(f"- [{name}]({url})" for name, url in native_sources),
        "",
        "## Rust source downloads",
        "",
        f"[Cargo.lock]({source_url}/Cargo.lock) records versions and checksums for the workspace, "
        "including build tools and tests. Cargo selects the dependencies for each build.",
        "",
    ]
    for package in tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))["package"]:
        source = package.get("source")
        if source is None:
            continue
        name, version = package["name"], package["version"]
        if source != "registry+https://github.com/rust-lang/crates.io-index":
            raise ValueError(f"No source download rule for {name} {version}: {source}")
        url = f"https://static.crates.io/crates/{name}/{name}-{version}.crate"
        lines.append(f"- [{name} {version}]({url})")
    return "\n".join(lines) + "\n"


def validate_tag(tag: str, manifest: Path) -> None:
    version = tomllib.loads(manifest.read_text(encoding="utf-8"))["package"]["version"]
    if tag != f"v{version}":
        raise ValueError(f"Tag {tag!r} does not match Cargo.toml version {version}")


def verify_package(directory: Path, name: str) -> str:
    """Require one checksum, matching bytes and an intact ZIP container."""
    manifest = (directory / "SHA256SUMS").read_text(encoding="ascii")
    rows = [line.split() for line in manifest.splitlines()]
    if len(rows) != 1 or len(rows[0]) != 2 or rows[0][1] != name:
        raise ValueError(f"Expected exactly one checksum for {name} in {directory}")
    digest = rows[0][0]
    path = directory / name
    with path.open("rb") as stream:
        actual = hashlib.file_digest(stream, "sha256").hexdigest()
    if digest != actual:
        raise ValueError(f"SHA-256 mismatch for {name}")
    with zipfile.ZipFile(path) as archive:
        if not archive.namelist():
            raise ValueError(f"Empty package: {name}")
        damaged = archive.testzip()
        if damaged:
            raise ValueError(f"Damaged ZIP member in {name}: {damaged}")
    return actual


def assemble(macos: Path, windows: Path, output: Path, *, tag: str, source_url: str) -> None:
    # Validate inputs and resolve source links before creating any publishable assets.
    inputs = [(macos, PACKAGES[0]), (windows, PACKAGES[1])]
    hashes = [verify_package(directory, name) for directory, name in inputs]
    sources = source_index(ROOT, source_url)
    output.mkdir(parents=True, exist_ok=False)
    try:
        checksums = []
        for (directory, name), digest in zip(inputs, hashes, strict=True):
            asset_name = f"{Path(name).stem}-{tag}.zip"
            shutil.copyfile(directory / name, output / asset_name)
            checksums.append(f"{digest}  {asset_name}\n")
        (output / "SHA256SUMS").write_text("".join(checksums), encoding="ascii")
        (output / "SOURCES.md").write_text(sources, encoding="utf-8")
    except Exception:
        shutil.rmtree(output)
        raise


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--manifest", type=Path, default=Path("crates/editor/Cargo.toml"))
    parser.add_argument("--check-tag", action="store_true")
    parser.add_argument("--macos", type=Path)
    parser.add_argument("--windows", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--source-url", help="GitHub tree URL of the exact source commit")
    args = parser.parse_args()
    validate_tag(args.tag, args.manifest)
    if args.check_tag:
        return
    if any(value is None for value in (args.macos, args.windows, args.output, args.source_url)):
        parser.error("assembly requires --macos, --windows, --output and --source-url")
    assemble(args.macos, args.windows, args.output, tag=args.tag, source_url=args.source_url)


if __name__ == "__main__":
    main()
