"""Refit scanner and Frontier calibration candidates from external references.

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

from .fit import STOCK_SEEDS, WAVELENGTH, Film, printing_observer, scanner
from .inputs import archive, array, read_apd
from .optics import donors
from .spectra import load_catalogue, sample_xyz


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


def positive_input(args, apd, sensor, correction):
    from .receiver import receiver
    from .reference import stock_anchors

    anchors, _ = stock_anchors(args.assets / "formation", lambda *x: printing_observer(apd, *x))
    terms = receiver(donors(args.optics), apd, sensor, correction, anchors)
    scale = json.loads((args.assets / "frontier/positive.json").read_bytes())["codes_per_OD"]
    return {"codes_per_OD": scale, "chromatic_terms": terms.tolist()}


def candidates(args):
    apd = read_apd(args.apd)
    files = {}

    def add(name, data):
        files[name] = (json.dumps(data, indent=2, allow_nan=False) + "\n").encode()

    if args.frontier:
        definition = json.loads(args.frontier.read_bytes())
        bands = array(definition, "wavelength_RGB", (len(WAVELENGTH), 4))
        correction = array(definition, "correction_rows", (3, 3))
        if not np.array_equal(bands[:, 0], WAVELENGTH) or np.any(bands[:, 1:] < 0):
            raise ValueError("expected nonnegative Frontier bands at 380:5:780 nm")
        add("positive.json", positive_input(args, apd, bands[:, 1:], correction))
        return files

    with archive(args.bank) as bank:
        camera = array(bank, "camera", (66, 3, 3))
        css = array(bank, "css", (66, 81, 3))
        white = array(bank, "white", (38, 81))
        bands = array(bank, "bands", (2, 81, 3))
        if args.correction:
            delta = array(bank, "delta", (81, 3))
            target = array(bank, "target", (3, 3))
    if any(np.min(a) < 0 for a in (css, white, bands)):
        raise ValueError("camera sensitivities and light spectra must be nonnegative")
    fit = scanner(donors(args.optics), apd, camera, css, white, bands)
    if fit.shape != (10, 7 * 9 * 3) or not np.isfinite(fit).all():
        raise ValueError("invalid scanner fit")
    files["characterization.f64"] = fit.tobytes()

    if args.correction:
        from ..frontier.bake import checked
        from ..spektrafilm.characteristic import COLOUR, GRAY
        from .fit import rows
        from .receiver import broaden_red, fit_bands, stock_scale

        _, films = catalogue_films(args.reference)
        provenance = json.loads((args.assets / "frontier/provenance.json").read_bytes())
        blob = checked(args.correction, provenance["source"]["scanner_correction"]["sha256"])
        correction = np.frombuffer(blob, "<f8", offset=128).reshape(3, 10)[:, :3]
        # The paired-frame target is relative to the first RGB light and the GFX 100.
        fitted = fit_bands(films, bands[0] * css[22], delta, correction, target)
        sensor = broaden_red(fitted)
        correction = rows(correction)
        positive = positive_input(args, apd, sensor, correction)
        add("positive.json", positive)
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
        "--reference", type=Path, help="nine-stock source calibration export for Frontier"
    )
    parser.add_argument(
        "--apd", type=Path, required=True, help="Academy wavelength,R,G,B table without header"
    )
    parser.add_argument("--optics", type=Path, required=True, help="still sheets and relative dyes")
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--bank", type=Path, help="camera, css, white and bands NPZ")
    source.add_argument(
        "--frontier", type=Path, help="refit only positive input from negative.json"
    )
    parser.add_argument(
        "--correction",
        type=Path,
        help="Frontier scanner-correction file; bank also needs delta and target",
    )
    parser.add_argument("--output", type=Path, required=True, help="fresh candidate directory")
    args = parser.parse_args(argv)
    if args.correction and not (args.bank and args.reference):
        parser.error("--correction needs --bank and --reference for the Frontier fit")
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
