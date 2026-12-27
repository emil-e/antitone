"""Generate the native colour-film catalogue and sampled components from material data."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import zlib

import numpy as np

from .materials import LIBRARY, ROOT, material_ids, read, unique_fields
from .printing import Enlarger, grey_transmission
from .projection import PRIOR, project
from .readout import AuthoringReference, time_medium


def paper_record(key, medium, reference):
    response = medium["response"]
    curves = response["density_curves"]
    scale = medium["calibration"]["dye_scale"]
    grey = reference.grey_log_h(response)
    timing = time_medium(response, grey, scale)
    # Keep the readout grid independent of wedge corrections that fit inside it.
    columns = list(zip(*curves, strict=True))
    return {
        "id": key,
        "name": medium["name"],
        "log_exposure": response["log_exposure"],
        "density_curves": curves,
        "scanner_min": [min(c) for c in columns],
        "scanner_max": [max(c) * max(1, gain) for c, gain in zip(columns, scale, strict=True)],
        "scanner_file": f"{key}-scan.cct.z",
        "positive_gray_logH": grey,
        "calibration": {"dye_scale": scale, "log_h_offset": timing},
    }


def generate(output, directory=LIBRARY):
    sources = {}

    def load_bytes(relative):
        data = (directory / relative).read_bytes()
        sources["assets/materials/" + relative] = sha256(data).hexdigest()
        return data

    def load(relative):
        return json.loads(load_bytes(relative), object_pairs_hook=unique_fields)

    catalogue = load("catalogue.json")
    projection = load("illumination/provenance.json")
    materials = {
        family: {key: load(f"{family}/{key}.json") for key in material_ids(catalogue, family)}
        for family in ("negative", "paper")
    }
    for entries in materials.values():
        for key, entry in entries.items():
            response = entry["response"]
            axis = response["log_exposure"]
            curves = response["density_curves"]
            if (
                len(axis) < 2
                or len(axis) != len(curves)
                or any(a >= b for a, b in zip(axis, axis[1:]))
                or any(len(row) != 3 for row in curves)
            ):
                raise ValueError(f"{key}: expected one dye triplet per increasing exposure")

    source = load("enlarger.json")
    enlarger = Enlarger(source)
    transmissions = {}
    negatives = []
    tables = {}
    files = {}
    for key, matrix, table in project(materials["negative"], projection, load_bytes(PRIOR)):
        samples = table.tobytes()
        stock = materials["negative"][key]
        # Variants may develop differently from exactly the same layer exposures.
        if samples not in tables:
            tables[samples] = f"{key}.f32.z"
            files[tables[samples]] = zlib.compress(samples, 9)
        film = {
            "id": key,
            "name": stock["name"],
            "matrix": matrix,
            **{
                field: stock["response"][field]
                for field in ("log_exposure", "density_curves", "dyes", "base", "support")
            },
            "exposure_file": tables[samples],
        }
        transmissions[key] = grey_transmission(film, table)
        negatives.append(film)

    # The reference is a frozen calibration, not a moving average of the
    # selectable catalogue. New papers need only its grey transmission.
    reference_dir = ROOT / "assets/looks/reference-print"
    model = read(reference_dir / "model.json")
    origin = model.pop("origin")
    coefficients = (reference_dir / "coefficients.f32.z").read_bytes()
    if sha256(coefficients).hexdigest() != origin["coefficients_sha256"]:
        raise ValueError("reference spectrum and coefficient grid do not match")
    transmission = np.zeros(81)
    transmission[4:65] = 10 ** -np.asarray(model["grey"])
    transmissions[None] = transmission

    reference = AuthoringReference()
    papers = []
    pairs = []
    filtration = {}
    for key, medium in materials["paper"].items():
        try:
            paper = paper_record(key, medium, reference)
        except ValueError as error:
            raise ValueError(f"{key}: {error}") from error
        filtration[key] = {}
        for cc, pair in enlarger.calibrate(paper, medium["response"], transmissions):
            filtration[key][pair["negative"] or "<reference>"] = cc
            pairs.append(pair)
        files[paper["scanner_file"]] = reference.table(
            medium["response"],
            paper["scanner_min"],
            paper["scanner_max"],
            catalogue["scanner_size"],
        )
        papers.append(paper)

    for name in (
        "assets/looks/reference-print/model.json",
        "assets/looks/reference-print/coefficients.f32.z",
        "scripts/film/formation.py",
        "scripts/film/materials.py",
        "scripts/film/projection.py",
        "scripts/film/printing.py",
        "scripts/film/reconstruction.py",
        "scripts/film/spectra.py",
        "scripts/film/readout.py",
        "scripts/film/requirements.txt",
        "scripts/frontier/requirements.txt",
        "assets/ocio/authoring-reference.json",
    ):
        sources[name] = sha256((ROOT / name).read_bytes()).hexdigest()

    runtime = {
        "schema": 7,
        "reference": model,
        "spectra_size": projection["spectra_size"],
        "wavelengths": projection["wavelengths"],
        "scanner_size": catalogue["scanner_size"],
        "negative": negatives,
        "paper": papers,
        "pairs": pairs,
        "authoring_reference": reference.parameters,
    }

    # Numerical libraries can differ even with the same source. Identify the
    # actual catalogue and tables, retaining the standalone 40-hex revision.
    def packed():
        return json.dumps(runtime, separators=(",", ":"), allow_nan=False).encode()

    products = {name: sha256(data).hexdigest() for name, data in files.items()}
    products["catalogue"] = sha256(packed()).hexdigest()
    identity = json.dumps([sources, products], sort_keys=True).encode()
    revision = sha256(identity).hexdigest()[:40]
    runtime["revision"] = revision
    files["catalog.json.z"] = zlib.compress(packed(), 9)

    labels = {"revision": revision}
    origins = {}
    for family, entries in materials.items():
        labels[family] = [
            {"id": key, "name": entry["name"], "credit": entry["credit"]}
            for key, entry in entries.items()
        ]
        origins[family] = {key: entry["origin"] for key, entry in entries.items()}

    output.mkdir(parents=True, exist_ok=False)
    for name, data in files.items():
        (output / name).write_bytes(data)
    (output / "selection.json").write_text(json.dumps(labels, indent=2) + "\n", newline="\n")
    index = [
        "// Generated by scripts/film/formation.py.",
        "pub(super) const FILES: &[(&str, &[u8])] = &[",
    ]
    index.extend(f'    ("{name}", include_bytes!("{name}")),' for name in sorted(files))
    index.append("];")
    (output / "index.rs").write_text("\n".join(index) + "\n", newline="\n")
    provenance = {
        "projection": projection,
        "reference": origin,
        "enlarger": source["origin"],
        "filtration_cc": filtration,
        "revision": revision,
        "sources": catalogue["sources"],
        "materials": origins,
        "source_sha256": sources,
        "files": {p.name: sha256(p.read_bytes()).hexdigest() for p in sorted(output.iterdir())},
    }
    (output / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n", newline="\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    generate(parser.parse_args().output)


if __name__ == "__main__":
    main()
