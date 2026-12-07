#!/usr/bin/env python3
"""Collect the editor's production Cargo licenses for a package."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
EDITOR_MANIFEST = ROOT / "crates/editor/Cargo.toml"


def collect_rust_notices(package, destination, supplements, licenses=None):
    licenses = ROOT / "licenses" if licenses is None else licenses
    directory = Path(package["manifest_path"]).parent
    paths = set()
    for path in directory.rglob("*"):
        name = path.name.lower()
        if path.is_file() and path.suffix.lower() not in (
            ".rs",
            ".c",
            ".cc",
            ".cpp",
            ".h",
            ".hpp",
            ".py",
        ):
            if (
                "license" in name
                or name.startswith(("copying", "copyright", "notice"))
                or name in ("ofl.txt", "ufl.txt", "hack-regular.txt")
            ):
                paths.add(path)
    if package.get("license_file"):
        paths.add(directory / package["license_file"])
    files = []
    for path in sorted(paths):
        relative = path.relative_to(directory)
        target = destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        # Cargo archives can carry epoch timestamps that Windows ZIP rejects.
        shutil.copyfile(path, target)
        files.append(str(relative))
    key = f"{package['name']}@{package['version']}"
    supplement = next((item for item in supplements if key in item["packages"]), None)
    if supplement:
        mode = supplement.get("mode", "mit")
        if mode == "text":
            # Upstream ships a notice file (often a SPDX pointer, not full license
            # text); preserve its original bytes rather than fabricating a template.
            source = licenses / supplement["file"]
            filename = source.name
            destination.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, destination / filename)
            files = sorted(files + [filename])
        else:
            destination.mkdir(parents=True, exist_ok=True)
            filename = "LICENSE-MIT-supplemental.txt"
            (destination / filename).write_text(
                supplement["copyright"] + "\n\n" + (licenses / "MIT-permission.txt").read_text()
            )
            files = sorted(files + [filename])
        provenance = {"packages": supplement["packages"], "mode": mode}
        for field in ("source", "note"):
            if supplement.get(field):
                provenance[field] = supplement[field]
        (destination / "notice-provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
        files = sorted(files + ["notice-provenance.json"])
    return sorted(files)


def write_rust_notices(notices, platform):
    command = [
        "cargo",
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--manifest-path",
        str(EDITOR_MANIFEST),
        "--filter-platform",
        platform,
    ]
    data = json.loads(subprocess.check_output(command, cwd=ROOT, text=True, encoding="utf-8"))
    # Metadata alone includes features unified across build, dev and runtime
    # uses. Select the editor's target dependency tree, not the workspace graph.
    tree = subprocess.check_output(
        [
            "cargo",
            "tree",
            "--locked",
            "--package",
            "antitone-editor",
            "--target",
            platform,
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
        cwd=ROOT,
        text=True,
        encoding="utf-8",
    )
    selected = {tuple(line.split()[:2]) for line in tree.splitlines()}
    workspace_members = set(data["workspace_members"])
    inventory = []
    supplements = json.loads((ROOT / "licenses/rust-notices.json").read_text())
    for package in sorted(data["packages"], key=lambda p: (p["name"], p["version"])):
        name_version = (package["name"], f"v{package['version']}")
        if name_version not in selected or package["id"] in workspace_members:
            continue
        target = notices / "Rust" / f"{package['name']}-{package['version']}"
        files = collect_rust_notices(package, target, supplements)
        if not files:
            print(
                f"WARNING: unresolved upstream notice files: {package['name']} {package['version']}; local test package only",
                file=sys.stderr,
            )
        inventory.append(
            {
                "name": package["name"],
                "version": package["version"],
                "license": package["license"],
                "repository": package["repository"],
                "source": package["source"],
                "notice_files": files,
                "notice_status": "collected; review required"
                if files
                else "unresolved: upstream notice files missing",
                "authors": package["authors"],
            }
        )
    (notices / "rust-dependencies.json").write_text(json.dumps(inventory, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform")
    parser.add_argument("notices", type=Path)
    arguments = parser.parse_args()
    write_rust_notices(arguments.notices, arguments.platform)
