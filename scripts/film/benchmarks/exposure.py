"""Compare film exposure grids to direct integration of Athanor chart spectra."""

import argparse
from io import StringIO
import json
from pathlib import Path
import zlib

import numpy as np

from .. import exposure, projection
from ..materials import LIBRARY, ROOT, material_ids, read
from .athanor import CHARTS, chart

FORMATION = ROOT / "assets/formation"
SOURCE = ROOT / "assets/spektrafilm"


def inventory(manifest, directory):
    """Check regeneration and count each exposure grid once, including across pushes."""
    packed = exposure.checked(directory / "catalog.json.z", manifest["files"]["catalog.json.z"])
    profiles = {p["id"]: p for p in json.loads(zlib.decompress(packed))["negative"]}
    names = material_ids(read(LIBRARY / "catalogue.json"), "negative")
    stocks = {name: read(LIBRARY / "negative" / f"{name}.json") for name in names}
    prior = (LIBRARY / projection.PRIOR).read_bytes()
    groups = {}
    seen = set()
    mismatches = []
    for name, matrix, table in projection.project(stocks, manifest["projection"], prior):
        profile = profiles[name]
        filename = profile["exposure_file"]
        grid = zlib.decompress(exposure.checked(directory / filename, manifest["files"][filename]))
        if table.tobytes() != grid or matrix != profile["matrix"]:
            mismatches.append(name)
        if filename not in seen:
            white = stocks[name]["calibration"]["illuminant"]
            groups.setdefault(white, []).append(name)
            seen.add(filename)
    return groups, mismatches


def summarize(errors):
    """Pool signed log10 errors over stocks and patches; retain layer-specific RMS."""
    stops = np.concatenate(errors) / np.log10(2)
    return {
        "rms": round(float(np.sqrt(np.mean(stops**2))), 5),
        "p95_abs": round(float(np.percentile(abs(stops), 95)), 5),
        "rgb_rms": np.sqrt(np.mean(stops**2, axis=0)).round(5).tolist(),
    }


def compare(standards, white, stocks, reflectance, directory=FORMATION):
    # Feed the existing benchmark's CSV interface without persisting measurements.
    light = standards[:, {"D55": 4, "T": 6}[white]]
    samples = StringIO()
    np.savetxt(samples, np.column_stack([standards[:, :4], light, reflectance.T]), delimiter=",")
    samples.seek(0)
    scores = exposure.evaluate(SOURCE, samples, stocks, directory)
    return {
        model: summarize([scores[stock][model] for stock in stocks])
        for model in ("catalogue", "bare", "formation")
    }


def benchmark(athanor, directory):
    manifest = read(directory / "provenance.json")
    groups, mismatches = inventory(manifest, directory)
    standards = projection.standards()
    charts = {}
    for name in CHARTS:
        _, chroma, spectra = chart(athanor, name)
        colours = spectra[chroma >= 4]
        charts[name] = {
            "patches": len(colours),
            "stops": {
                white: compare(standards, white, stocks, colours, directory)
                for white, stocks in groups.items()
            },
        }
    return {
        "formation": manifest["revision"],
        "spektrafilm": read(SOURCE / "provenance.json")["revision"],
        "projection_mismatches": mismatches,
        "stocks": groups,
        "charts": charts,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("athanor", type=Path, help="pinned Athanor tree containing data/charts")
    parser.add_argument("--exposures", type=Path, default=FORMATION, help="formation directory")
    args = parser.parse_args()
    try:
        result = benchmark(args.athanor, args.exposures)
        print(json.dumps(result, indent=2, allow_nan=False))
    except (OSError, ValueError, KeyError, zlib.error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
