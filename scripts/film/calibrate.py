"""Refit scanner, paper and Frontier calibration candidates from external references.

The neutral exposure calculation adapts Andrea Volpato's spektrafilm (GPLv3,
https://github.com/andreavolpato/spektrafilm). See assets/spektrafilm/ for the
code license, CC BY-SA 4.0 data terms, modifications and Academy APD notice.
"""

import argparse
from hashlib import sha256
import json
from pathlib import Path
from zipfile import BadZipFile
import zlib

import numpy as np

from .fit import STOCK_SEEDS, Film, paper, scanner
from .inputs import archive, array
from .spectra import load_catalogue, sample_xyz

APD_SHA256 = "50bfb192b467f41a6903e44c4d4f15bb5413937f8b94b0696330019d37952f1f"


def grey_exposure(profile, irradiance, remap):
    """Project before sampling to retain the scalar calibration's summation order."""
    xyz = [sum(value * 0.18 for value in row) for row in profile["matrix"]]

    def project(i, j):
        spectrum = irradiance[i, j]
        return np.array(
            [
                sum(
                    float(power) * sensitivity[c]
                    for power, sensitivity in zip(spectrum, profile["sensitivity"])
                )
                for c in range(3)
            ]
        )

    return sample_xyz(xyz, remap, project)


def catalogue_films(directory):
    catalogue, irradiance, remaps = load_catalogue(directory)
    stocks = {p["id"]: p for p in catalogue["negative"]}
    films = {}
    for name in STOCK_SEEDS:
        profile = stocks[name]
        light = grey_exposure(profile, irradiance, remaps[profile["illuminant"]])
        films[name] = Film(profile, light)
    return catalogue, films


def candidates(args):
    apd = np.loadtxt(args.apd, delimiter=",", dtype="<f8")
    if apd.shape != (186, 4) or sha256(apd.tobytes()).hexdigest() != APD_SHA256:
        raise ValueError("unexpected APD responsivities")

    catalogue, films = catalogue_films(args.assets / "spektrafilm")
    files = {}

    def add(name, data):
        files[name] = (json.dumps(data, indent=2, allow_nan=False) + "\n").encode()

    if args.records:
        matrices = json.loads(args.records.read_bytes())
        if not isinstance(matrices, dict):
            raise ValueError("expected a JSON object of record transforms")
        transforms = [array(matrices, key, (3, 3)) for key in ("exposure", "density", "basis")]
        if any(np.linalg.matrix_rank(m) != 3 for m in transforms):
            raise ValueError("record transforms must be invertible")
        records, media = paper(films, apd, catalogue, *transforms)
        add("records.json", records.tolist())
        add("direct-paper.json", {name: matrix.tolist() for name, matrix in media.items()})

    if args.bank:
        with archive(args.bank) as bank:
            camera = array(bank, "camera", (66, 3, 3))
            css = array(bank, "css", (66, 81, 3))
            white = array(bank, "white", (38, 81))
            bands = array(bank, "bands", (2, 81, 3))
            delta = array(bank, "delta", (81, 3))
            if args.correction:
                target = array(bank, "target", (3, 3))
        if any(np.min(a) < 0 for a in (css, white, bands)):
            raise ValueError("camera sensitivities and light spectra must be nonnegative")
        fit = scanner(films, apd, camera, css, white, bands, delta)
        if fit.shape != (10, 117) or not np.isfinite(fit).all():
            raise ValueError("invalid scanner fit")
        files["characterization.f64"] = fit.tobytes()

    if args.correction:
        from ..frontier.bake import checked
        from ..spektrafilm.characteristic import COLOUR, GRAY
        from .fit import WAVELENGTH, rows
        from .receiver import broaden_red, fit_bands, receiver, stock_scale

        provenance = json.loads((args.assets / "frontier/provenance.json").read_bytes())
        blob = checked(args.correction, provenance["source"]["scanner_correction"]["sha256"])
        correction = np.frombuffer(blob, "<f8", offset=128).reshape(3, 10)[:, :3]
        # The paired-frame target is relative to the first RGB light and the GFX 100.
        fitted = fit_bands(films, bands[0] * css[22], delta, correction, target)
        sensor = broaden_red(fitted)
        correction = rows(correction)
        density = receiver(films, apd, sensor, correction, delta, *transforms)
        add("frontier-density-rows.json", density.tolist())

        positive = json.loads((args.assets / "frontier/positive.json").read_bytes())
        reference_span = positive["codes_per_OD"] * (
            COLOUR.density(GRAY * 4) - COLOUR.density(GRAY / 4)
        )
        add(
            "negative.json",
            {
                "codes_per_OD": stock_scale(films, sensor, correction, reference_span),
                "correction_rows": correction.tolist(),
                "wavelength_RGB": np.column_stack((WAVELENGTH, sensor)).tolist(),
            },
        )
    return files


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--assets", type=Path, default=Path("assets"))
    parser.add_argument(
        "--apd", type=Path, required=True, help="Academy wavelength,R,G,B table without header"
    )
    parser.add_argument("--bank", type=Path, help="NPZ of camera, css, white, bands and delta")
    parser.add_argument(
        "--records",
        type=Path,
        help="JSON of exposure, density and basis matrices in row order",
    )
    parser.add_argument(
        "--correction", type=Path, help="Frontier scanner-correction file; bank also needs target"
    )
    parser.add_argument("--output", type=Path, required=True, help="fresh candidate directory")
    args = parser.parse_args(argv)
    if not (args.bank or args.records):
        parser.error("supply --bank for scanner calibration and/or --records for paper")
    if args.correction and not (args.records and args.bank):
        parser.error("Frontier calibration also needs --records and --bank")
    if args.output.exists():
        parser.error("choose a fresh output directory")

    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            files = candidates(args)
    except (
        ValueError,
        KeyError,
        OSError,
        FloatingPointError,
        BadZipFile,
        EOFError,
        zlib.error,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))

    args.output.mkdir(parents=True)
    for name, data in files.items():
        (args.output / name).write_bytes(data)
        print(name, sha256(data).hexdigest())


if __name__ == "__main__":
    main()
