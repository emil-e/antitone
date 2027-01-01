"""Test scanner forward responses on measured Gold transmission, without inversion."""

import argparse
from collections import defaultdict
from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
import sys
from zipfile import BadZipFile
import zlib

import numpy as np

from ..fit import WAVELENGTH, camera_fit, rgb_sensors, rows, scanner_targets
from ..inputs import read_apd
from ..materials import ROOT
from ..optics import donors
from ..scanner_inputs import (
    D65,
    SRGB,
    academy_table,
    balanced,
    camera_basis,
    camera_pairs,
    cameras,
    nominal_bands,
    srgb_to_ap1,
    warm_lights,
)
from .athanor import readings

SCAN = ROOT / "assets/scan"
GOLD = "74b3630d824bd7c41afe46d64c9091192af990c80766e17297ac879d4fa2118d"


def transmission(root, meter_nm):
    source = ("film_spectra/gold200_323_i1pro_transmission_b.cgats.txt", GOLD)
    fields = readings(root, source)
    # The last two patch readings are flagged as misreads. Weak source power
    # below 410 nm also gives negative measurements on some patches.
    nm = np.arange(410, 731, 10)
    power = np.column_stack([fields[f"SPECTRAL_NM{x}"][:24] for x in nm]).astype(float)
    od = -np.log10(power[1:] / power[0])

    def sample(wavelength):
        return 10 ** -np.stack([np.interp(wavelength, nm, row) for row in od])

    return sample(WAVELENGTH), sample(meter_nm)


def density(transmittance, sensor):
    flux = transmittance @ sensor
    return -np.log10(flux[..., 1:, :] / flux[..., :1, :])


def scores(truth, observed, models):
    terms = np.column_stack((truth, truth**2, truth * np.roll(truth, -1, axis=1)))
    error = terms @ models - observed
    if not np.isfinite(error).all():
        raise ValueError("nonfinite density prediction or measurement")
    return np.sqrt(np.mean(error**2)), np.percentile(abs(error), 95)


def predict(camera, coefficients):
    features = rows(np.linalg.inv(camera)).reshape(-1, 9)
    design = np.column_stack((np.ones(len(features)), features))
    return (design @ coefficients).reshape(len(features), -1, 9, 3)


def rgb_models(camera, separated, simultaneous, summed):
    return {
        "separated": predict(camera, separated),
        "separated-srgb": predict(srgb_to_ap1(D65), separated),
        "simultaneous": predict(camera, simultaneous),
        "summed": summed,
    }


def installed(camera, *, coefficients=None, simultaneous=None, summed=None):
    """Project the installed fits or candidate files for a bank of cameras."""

    def load(candidate, filename, shape):
        path = candidate or SCAN / filename
        return np.frombuffer(path.read_bytes(), "<f8").reshape(shape)

    scan = load(coefficients, "characterization.f64", (10, 7 * 27))
    models = rgb_models(
        camera,
        scan[:, -27:],
        load(simultaneous, "simultaneous-rgb.f64", (10, 27)),
        load(summed, "summed-rgb.f64", (9, 3)),
    )
    return predict(camera, scan), models


def held_out(camera, maker, targets):
    """Exclude the whole maker from both matrix regression and the pooled model."""
    models = defaultdict(lambda: np.empty_like(targets[:, :1]))
    for name in np.unique(maker):
        test = maker == name
        train = ~test
        separated, simultaneous, summed = targets[train].transpose(1, 0, 2, 3)
        fold = rgb_models(
            camera[test],
            camera_fit(camera[train], separated),
            camera_fit(camera[train], simultaneous),
            summed.mean(0),
        )
        for label, model in fold.items():
            models[label][test] = model
    return models


def base_balanced(film, sensor, bands):
    # Balancing at clear film changes the lamp powers. The base is already
    # in the sensor weights, so apply only the patch-to-base transmission.
    base, _ = rgb_sensors(sensor * film[0, :, None], bands)
    return density(film / film[0], base)


def holdout(optics, meter, camera, sensor, film, truth):
    names = np.array([pair["libraw"] for pair in camera_pairs()])
    maker = np.array([name.split()[0] for name in names])
    bands = nominal_bands()
    simultaneous, summed = rgb_sensors(sensor, bands)
    # The donor reader reports input digests. Keep stdout machine-readable.
    with redirect_stdout(sys.stderr):
        families = [sensor[:, None] * bands, simultaneous, summed]
        targets = scanner_targets(donors(optics), meter, families)
    models = held_out(camera, maker, targets)

    captures = {
        "simultaneous": density(film, simultaneous),
        "simultaneous-base": base_balanced(film, sensor, bands),
        "summed": density(film, summed),
    }
    groups = {"all": slice(None), **{name: maker == name for name in np.unique(maker)}}
    groups["D850"] = names == "Nikon D850"
    for group, select in groups.items():
        for capture, measured in captures.items():
            for name, model in models.items():
                yield group, capture, name, scores(truth, measured[select], model[select])


def compare(args, meter):
    from ..projection import standards

    raw, css = cameras(args.source)
    camera = camera_basis(raw, SRGB.sum(1))
    film, reference = transmission(args.athanor, meter[:, 0])
    truth = density(reference, meter[:, 1:])
    day = standards()[:, 5]
    sensor = balanced(css, raw, day)
    if args.holdout:
        yield from holdout(args.holdout, meter, camera, sensor, film, truth)
        return

    scan, models = installed(
        camera, coefficients=args.coefficients, simultaneous=args.simultaneous, summed=args.summed
    )
    v1, v2 = warm_lights()
    for name, light, knot in [("V1", v1, 0), ("V2", v2, 1), ("D65", day, 3)]:
        measured = density(film, css * light[:, None])
        yield name, "matched", scores(truth, measured, scan[:, knot])
        if knot != 3:
            yield name, "6500K", scores(truth, measured, scan[:, 3])

    bands = nominal_bands()
    simultaneous, summed = rgb_sensors(sensor, bands)
    captures = {
        "separated": sensor[:, None] * bands,
        "simultaneous": simultaneous,
        "summed": summed,
    }
    for capture, weights in captures.items():
        measured = density(film, weights)
        for name, model in models.items():
            yield capture, name, scores(truth, measured, model)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("athanor", type=Path)
    parser.add_argument("--source", type=Path, required=True)
    apd = parser.add_mutually_exclusive_group(required=True)
    apd.add_argument("--apd", type=Path)
    apd.add_argument("--academy", type=Path)
    parser.add_argument("--coefficients", type=Path, help="candidate characterization.f64")
    parser.add_argument("--simultaneous", type=Path, help="candidate simultaneous-rgb.f64")
    parser.add_argument("--summed", type=Path, help="candidate summed-rgb.f64")
    parser.add_argument(
        "--holdout", type=Path, metavar="OPTICS", help="refit by maker from optics.npz"
    )
    args = parser.parse_args()
    if args.holdout and (args.coefficients or args.simultaneous or args.summed):
        parser.error("--holdout refits models instead of reading coefficients")
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            meter = read_apd(args.apd or StringIO(academy_table(args.academy)))
            results = list(compare(args, meter))
    except (
        OSError,
        BadZipFile,
        EOFError,
        zlib.error,
        ValueError,
        ImportError,
        IndexError,
        KeyError,
        FloatingPointError,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))
    print(("group," if args.holdout else "") + "capture,model,rms_od,p95_absolute_od")
    for *labels, (rms, tail) in results:
        print(*labels, f"{rms:.7f}", f"{tail:.7f}", sep=",")


if __name__ == "__main__":
    main()
