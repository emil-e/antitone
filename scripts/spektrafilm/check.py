#!/usr/bin/env python3
"""Validate generated spektrafilm data/provenance without an upstream environment."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import struct
import zlib

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "assets/spektrafilm"


def validate(folder, files=None):
    provenance = json.loads((folder / "provenance.json").read_bytes())
    if provenance.get("schema") != 2:
        raise ValueError("unsupported generator provenance")
    for field, path in [
        ("generator_sha256", ROOT / "scripts/spektrafilm/export.py"),
        ("characteristic_sha256", ROOT / "scripts/spektrafilm/characteristic.py"),
        ("characteristic_definition_sha256", ROOT / "assets/looks/reference-negative.json"),
        ("reference_helper_sha256", ROOT / "scripts/spektrafilm/reference.cpp"),
        ("environment_lock_sha256", ROOT / "scripts/spektrafilm/requirements.lock"),
        ("build_tool_sha256", ROOT / "scripts/spektrafilm/build.py"),
        ("authoring_reference_sha256", ROOT / "assets/ocio/authoring-reference.json"),
    ]:
        if hashlib.sha256(path.read_bytes()).hexdigest() != provenance[field]:
            raise ValueError("producer identity changed: " + field)

    local = provenance["local_materials"]
    producer = ROOT / "scripts/spektrafilm/source_materials.py"
    if hashlib.sha256(producer.read_bytes()).hexdigest() != local["producer_sha256"]:
        raise ValueError("colour material reconstruction producer changed")
    current = {
        path.relative_to(ROOT).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in sorted((ASSETS / "sources").glob("*.json"))
    }
    if current != local["source_sha256"]:
        raise ValueError("colour material source identity changed")
    if files is None:
        files = {
            name: (folder / name).read_bytes()
            for name in provenance["files"]
            if name != "conformance.json"
        }
    for name, record in provenance["files"].items():
        data = (
            (
                (ROOT / "tests/fixtures/spektrafilm/conformance.json")
                if folder.resolve() == ASSETS.resolve()
                else folder / name
            ).read_bytes()
            if name == "conformance.json"
            else files[name]
        )
        if len(data) != record["bytes"] or hashlib.sha256(data).hexdigest() != record["sha256"]:
            raise ValueError("component identity changed: " + name)
    catalog = json.loads(zlib.decompress(files["catalog.json.z"]))
    if catalog["schema"] != 2:
        raise ValueError("unsupported catalogue schema")
    labels = json.loads(files["selection.json"])
    if catalog["revision"] != provenance["revision"] or labels["revision"] != catalog["revision"]:
        raise ValueError("source pin mismatch")
    sources = {}
    for kind in ["negative", "paper"]:
        entries = [{"id": v["id"], "name": v["name"]} for v in labels[kind]]
        if entries != [{"id": v["id"], "name": v["name"]} for v in catalog[kind]]:
            raise ValueError("label/data mismatch")
        sources.update({v["id"]: v["source"] for v in labels[kind] if "source" in v})
    if set(sources) != set(local["reconstruction"]):
        raise ValueError("local material attribution mismatch")
    negative = {v["id"] for v in catalog["negative"]}
    paper = {v["id"] for v in catalog["paper"]}
    if {(v["negative"], v["paper"]) for v in catalog["pairs"]} != {
        (f, p) for f in negative for p in paper
    }:
        raise ValueError("incomplete pairs")
    if len(catalog["pairs"]) != len(negative) * len(paper):
        raise ValueError("duplicate pairs")
    n = catalog["spectra_size"]
    w = catalog["wavelengths"]
    size = catalog["scanner_size"]
    spectra = zlib.decompress(files["irradiance_xy_tc.f16.z"])
    if len(spectra) != n * n * w * 2:
        raise ValueError("spectral family shape")
    if not all(float("-inf") < v[0] < float("inf") for v in struct.iter_unpack("<e", spectra)):
        raise ValueError("nonfinite spectral family")
    if set(provenance["paper_output_validation"]) != paper:
        raise ValueError("incomplete paper finishing coverage")
    for medium in catalog["paper"]:
        gray = medium["positive_gray_logH"]
        if len(gray) != 3 or not all(math.isfinite(v) for v in gray):
            raise ValueError("invalid paper grey exposure")
        values = zlib.decompress(files[medium["scanner_file"]])
        if len(values) != size**3 * 12:
            raise ValueError("scanner component shape")
        if not all(float("-inf") < v[0] < float("inf") for v in struct.iter_unpack("<f", values)):
            raise ValueError("nonfinite scanner")
    for filename in catalog["remap"].values():
        if len(zlib.decompress(files[filename])) != n * n * 16:
            raise ValueError("input-gamut shape")
    return {
        "negative_profiles": len(negative),
        "print_media": len(paper),
        "pairs": len(catalog["pairs"]),
        "runtime_bytes": sum(len(v) for name, v in files.items() if name.endswith(".z")),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate", type=Path)
    args = parser.parse_args()
    print(json.dumps(validate(args.candidate or ASSETS), indent=2))
