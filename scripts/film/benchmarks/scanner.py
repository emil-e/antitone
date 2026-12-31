"""Test scanner forward responses on measured Gold transmission, without inversion."""

import argparse
from io import StringIO
from pathlib import Path

import numpy as np

from ..fit import WAVELENGTH, rows
from ..inputs import read_apd
from ..materials import ROOT
from ..projection import standards
from ..scanner_inputs import (
    SRGB,
    academy_table,
    balanced,
    camera_basis,
    cameras,
    warm_lights,
    nominal_bands,
)
from .athanor import readings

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


def compare(args, meter):
    raw, css = cameras(args.source, weta_only=True)
    camera = camera_basis(raw, SRGB.sum(1))
    features = np.column_stack((np.ones(len(raw)), rows(np.linalg.inv(camera)).reshape(-1, 9)))

    def predict(path, count):
        data = np.frombuffer(path.read_bytes(), "<f8").reshape(10, count * 27)
        return (features @ data).reshape(len(raw), count, 9, 3)

    scan = predict(args.coefficients, 7)
    film, reference = transmission(args.athanor, meter[:, 0])
    truth = density(reference, meter[:, 1:])
    v1, v2 = warm_lights()
    day = standards()[:, 5]
    for name, light, knot in [("V1", v1, 0), ("V2", v2, 1), ("D65", day, 3)]:
        measured = density(film, css * light[:, None])
        yield name, "matched", scores(truth, measured, scan[:, knot])
        if knot != 3:
            yield name, "6500K", scores(truth, measured, scan[:, 3])

    # The benchmark uses measured sensitivities, even for the 380 nm bin.
    sensor = balanced(css, raw, day)
    lamps = nominal_bands()
    separated = density(film, sensor[:, None] * lamps)
    primary = (sensor[:, None] * lamps).sum(axis=2)
    mixed = (lamps / primary[:, :, None]).sum(axis=-1, keepdims=True)
    simultaneous = density(film, sensor[:, None] * mixed)
    models = {"separated": scan[:, -1:]}
    if args.simultaneous:
        models["simultaneous"] = predict(args.simultaneous, 1)
    for name, model in models.items():
        yield "separated", name, scores(truth, separated, model)
        yield "simultaneous", name, scores(truth, simultaneous, model)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("athanor", type=Path)
    parser.add_argument("--source", type=Path, required=True)
    apd = parser.add_mutually_exclusive_group(required=True)
    apd.add_argument("--apd", type=Path)
    apd.add_argument("--academy", type=Path)
    parser.add_argument(
        "--coefficients", type=Path, default=ROOT / "assets/scan/characterization.f64"
    )
    parser.add_argument("--simultaneous", type=Path, help="additional model to compare")
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            meter = read_apd(args.apd or StringIO(academy_table(args.academy)))
            results = list(compare(args, meter))
    except (
        OSError,
        ValueError,
        ImportError,
        IndexError,
        KeyError,
        FloatingPointError,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))
    print("capture,model,rms_od,p95_absolute_od")
    for capture, model, (rms, tail) in results:
        print(f"{capture},{model},{rms:.7f},{tail:.7f}")


if __name__ == "__main__":
    main()
