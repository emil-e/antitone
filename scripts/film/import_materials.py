"""Write editable candidates from the verified Spektrafilm export and profiles.

Adapted from Andrea Volpato's spektrafilm (GPLv3); imported profile data
remain CC BY-SA 4.0. See assets/spektrafilm for sources and notices.
"""

import argparse
from hashlib import sha256
import json
from pathlib import Path

import numpy as np

from scripts.spektrafilm import source_materials as charts
from scripts.spektrafilm.check import ASSETS, validate

from .calibrate import grey_exposure
from .materials import producer_hashes, read, write_material
from .spectra import load_catalogue

NOTICE = (
    "Derived from spektrafilm, Copyright (c) 2026 Andrea Volpato. "
    "https://github.com/andreavolpato/spektrafilm. Modified by Antitone contributors. "
    "CC BY-SA 4.0, https://creativecommons.org/licenses/by-sa/4.0/. "
    "See assets/spektrafilm/LICENSE-data.txt and CHANGELOG.txt."
)


def sensitivity(data):
    log_s = np.asarray(data["log_sensitivity"], dtype=float)
    return (10 ** np.where(np.isnan(log_s), -np.inf, log_s)).tolist()


def chart_paper(name):
    """Recover the viewing spectra of a reconstructed medium, not its fitted curves."""
    source = read(charts.SOURCES / (name + ".json"))
    figures = source["figures"]
    spectral = figures["spectral_density"]["samples"]
    axis = np.arange(380, 781, 5)
    dyes = charts.interpolate_columns(axis, spectral, charts.DYES)

    # These sheets supply no separate base. Use the same sensitometric toe
    # as the source reconstruction; later samples don't enter the estimate.
    samples = figures["characteristic"]["samples"]
    toe = min(samples[c][0][0] for c in charts.RECORDS)
    target = charts.interpolate_columns(np.array([toe]), samples, charts.RECORDS)
    status = read(charts.SOURCES / "densitometry.json")["statuses"][source["density_status"]]
    products = charts.density_weights(axis, status)
    _, base, _ = charts.reconstruct_density(target, spectral, axis, dyes, products)
    traces = figures["sensitivity"]["samples"]
    layers = []
    for channel in charts.RECORDS:
        nm, log_s = np.asarray(traces[channel]).T
        layers.append(10 ** np.interp(axis, nm, log_s, left=-np.inf, right=-np.inf))
    return {
        "sensitivity": np.column_stack(layers).tolist(),
        "viewing_illuminant": source["viewing_illuminant"],
        "base": base.tolist(),
        "dyes": dyes.tolist(),
    }


def import_materials(profiles, output):
    validate(ASSETS)
    source, spectra, remaps = load_catalogue(ASSETS)
    labels = json.loads((ASSETS / "selection.json").read_bytes())
    output.mkdir(parents=True, exist_ok=False)
    metadata = None
    catalogue = {
        "negative": [],
        "paper": [],
        "scanner_size": source["scanner_size"],
    }
    for family in ("negative", "paper"):
        (output / family).mkdir()
        for entry, item in zip(labels[family], source[family], strict=True):
            key = item["id"]
            catalogue[family].append(key)
            digest = source["source_profile_sha256"].get(key + ".json")
            if ("source" in entry) == (digest is not None):
                raise ValueError(f"ambiguous profile origin: {key}")
            origin = {"notice": NOTICE, "profile": f"spektrafilm:{key}"}
            if digest:
                raw = (profiles / (key + ".json")).read_bytes()
                if sha256(raw).hexdigest() != digest:
                    raise ValueError(f"expected pinned upstream profile: {key}")
                profile = json.loads(raw)
                notices = {
                    k: profile["metadata"][k]
                    for k in ("copyright", "license", "citation", "datasource")
                }
                if metadata is not None and notices != metadata:
                    raise ValueError(f"distinct profile notices need separate attribution: {key}")
                metadata = notices
                data = profile["data"]
                origin["spektrafilm_profile_sha256"] = digest
                credit = "profile adapted from spektrafilm."
            else:
                data = None
                origin["antitone_reconstruction"] = entry["source"]
                credit = f"Antitone reconstruction from {entry['source']}."

            response = {field: item[field] for field in ("log_exposure", "density_curves")}
            record = {
                "name": item["name"],
                "credit": credit,
                "origin": origin,
                "response": response,
            }
            if family == "negative":
                if item["gamma"] != [1, 1, 1]:
                    raise ValueError("S4 expects log exposures in the source curve coordinates")
                response.update({field: item[field] for field in ("dyes", "base", "support")})
                if data is None:
                    response["sensitivity"] = item["sensitivity"]
                else:
                    response["sensitivity"] = sensitivity(data)
                illuminant = item["illuminant"]
                record["calibration"] = {
                    "illuminant": illuminant,
                    "grey": grey_exposure(item, spectra, remaps[illuminant]).tolist(),
                }
            else:
                if data is None:
                    response.update(chart_paper(key))
                else:
                    response["sensitivity"] = sensitivity(data)
                    response["viewing_illuminant"] = profile["info"]["viewing_illuminant"]
                    response["base"] = data["base_density"]
                    response["dyes"] = data["channel_density"]
                record["calibration"] = {"dye_scale": [1, 1, 1]}
            write_material(output / family / (key + ".json"), record)

    catalogue["sources"] = {
        "spektrafilm": {
            "credit": NOTICE,
            "revision": source["revision"],
            "export_sha256": sha256((ASSETS / "provenance.json").read_bytes()).hexdigest(),
            "producer_sha256": producer_hashes("import_materials.py", "spectra.py", "calibrate.py"),
            **metadata,
        }
    }
    (output / "catalogue.json").write_text(json.dumps(catalogue, indent=2) + "\n", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profiles", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="fresh candidate directory")
    args = parser.parse_args()
    import_materials(args.profiles, args.output)


if __name__ == "__main__":
    main()
