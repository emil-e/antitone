#!/usr/bin/env python3
"""Check local links and heading references in the repository’s Markdown files."""

import os
import re
import sys

# Vendored upstream source keeps its own links; this gate covers authored docs.
# PROVENANCE.md is authored and links into the repo, so it stays checked while
# the upstream sources around it are excluded.
EXCLUDED_DIRS = {".git", ".worktrees", "node_modules", ".cache", "target", "samples", "vendor"}
AUTHORED_IN_VENDOR = {os.path.join("vendor", "dng-sdk", "PROVENANCE.md")}


def md_files(root):
    files = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in EXCLUDED_DIRS]
        files.extend(
            os.path.normpath(os.path.join(dirpath, f)) for f in filenames if f.endswith(".md")
        )
    return sorted(set(files) | AUTHORED_IN_VENDOR)


def read(path):
    try:
        with open(path, encoding="utf-8") as fh:
            return fh.read()
    except OSError as exc:
        fail(f"cannot read {path}: {exc}")


def fail(message):
    print(f"error: {message}", file=sys.stderr)
    sys.exit(1)


def slug(heading):
    text = re.sub(r"[^\w\s-]", "", heading.strip().strip("#").strip())
    return re.sub(r"\s+", "-", text.strip()).lower()  # GitHub keeps underscores


def check_links(files):
    anchors = {
        p: {slug(m.group(2)) for m in re.finditer(r"^(#{1,6})\s+(.*)", read(p), re.M)}
        for p in files
    }
    broken = []
    for p in files:
        for m in re.finditer(r"\[[^\]]*\]\(([^)]+)\)", read(p)):
            target_url = m.group(1)
            if target_url.startswith(("http", "mailto:", "<")):
                continue
            path_part = target_url.split("#")[0]
            if not path_part:
                if "#" in target_url and target_url.split("#", 1)[1] not in anchors[p]:
                    broken.append(f"{p}: missing anchor: {target_url}")
                continue
            target = os.path.normpath(os.path.join(os.path.dirname(p), path_part))
            if not os.path.exists(target):
                broken.append(f"{p}: missing file: {target_url}")
            elif "#" in target_url and target in anchors:
                if target_url.split("#", 1)[1] not in anchors[target]:
                    broken.append(f"{p}: missing anchor: {target_url}")
    return broken


def main():
    if len(sys.argv) != 1:
        fail("usage: check-docs.py")
    if not os.path.exists(".git"):
        # In a linked worktree .git is a file pointing at the main checkout.
        fail("run from the repository or worktree root")
    files = md_files(".")
    broken = check_links(files)
    print(f"{len(files)} markdown files checked")
    print(f"broken links: {len(broken)}")
    for entry in broken:
        print(f"  {entry}")
    if broken:
        sys.exit(1)


if __name__ == "__main__":
    main()
