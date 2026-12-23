#!/usr/bin/env python3
"""Copy the notices for the vendored DNG SDK and its linked dependencies."""

import argparse
from pathlib import Path
import shutil


SDK_NOTICES = (
    "LICENSE.txt",
    "PROVENANCE.md",
    "libjpeg/README",
    "libjxl/libjxl/LICENSE",
    "libjxl/libjxl/third_party/skcms/LICENSE",
    "libjxl/libjxl/third_party/highway/LICENSE",
    "libjxl/libjxl/third_party/highway/LICENSE-BSD3",
    "libjxl/libjxl/third_party/brotli/LICENSE",
    "xmp/toolkit/XMPCore/third-party/expat/public/lib/expat.h",
    "xmp/toolkit/XMPCore/third-party/uuid/source/COPYING",
    "xmp/toolkit/third-party/zlib/zlib.h",
    "xmp/toolkit/third-party/zuid/sources/MD5.cpp",
    "xmp/toolkit/third-party/zuid/sources/ZUIDSysDep.cpp",
)


def copy_dng_notices(root: Path, destination: Path) -> None:
    sdk = root / "vendor/dng-sdk"
    for path in SDK_NOTICES:
        target = destination / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(sdk / path, target)
    shutil.copyfile(root / "licenses/BSL-1.0.txt", destination / "BSL-1.0.txt")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    copy_dng_notices(Path(__file__).resolve().parents[1], args.destination)
