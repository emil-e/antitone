"""Compare broadband scanner fits on measured and simulated negative transmissions.

Every scanner is simulated. The last density sample in each series is the
neutral pick, never a scored colour. See studies/scanner-characterization.
"""

import argparse
from collections import defaultdict
import csv
from pathlib import Path
import re
import sys

import numpy as np
from scipy.stats import qmc

from scripts.frontier import bake
from scripts.spektrafilm.characteristic import COLOUR, GRAY

from .. import broadband
from ..broadband_inputs import illuminant
from ..fit import WAVELENGTH, printing_observer, rows
from ..inputs import read_apd
from ..materials import LIBRARY, ROOT, read
from ..optics import STILLS
from ..printing import LIGHT_FLOOR
from ..scanner_inputs import AP1, BRADFORD, D65, srgb_to_ap1
from . import athanor, scanner
from .inhibition import develop
from .scanner_photographs import inverse

FUJI = ("fujifilm_c200", "fujifilm_pro_400h", "fujifilm_xtra_400")
CONES = (BRADFORD @ AP1).T
OPPONENT = np.array([[1, 0, -1], [1, -2, 1]]) / np.sqrt([[2], [6]])


def triangles():
    """Independent passband family with deliberately variable red reach (nm)."""
    u = qmc.Sobol(6, scramble=True, seed=281).random_base2(5)
    center = [590, 515, 435] + u[:, :3] * [55, 40, 45]
    fwhm = [55, 55, 50] + u[:, 3:] * [60, 45, 40]
    distance = abs(WAVELENGTH[:, None] - center[:, None])
    return np.maximum(1 - distance / fwhm[:, None], 0)


def negatives(root, apd):
    # The first transmission is the base. The last reliable patch is A24.
    film, reference = scanner.transmission(root, apd[:, 0])
    gold = scanner.density(reference, apd[:, 1:])
    yield "Gold-full", None, film, gold
    yield "Gold-out", "kodak_gold_200", film, gold

    _, _, chart = athanor.chart(root, "SG")
    bracket = np.vstack([chart * level for level in (0.25, 1, 4)])
    scene = np.vstack([bracket, np.full(len(WAVELENGTH), GRAY)])
    for name in (*STILLS, *FUJI):
        stock = read(LIBRARY / "negative" / f"{name}.json")
        response, calibration = stock["response"], stock["calibration"]
        light = illuminant(calibration["illuminant"])
        incident = light[:, None] * response["sensitivity"]
        exposure = (scene @ incident) / (GRAY * incident.sum(0)) * calibration["grey"]
        amounts = develop(response, np.log10(exposure + LIGHT_FLOOR), 4)
        base, dyes, support = (np.array(response[k]) for k in ("base", "dyes", "support"))
        meter = printing_observer(apd, base, dyes, support)
        film = (10.0**-base * support) * 10.0 ** (-np.vstack([np.zeros(3), amounts]) @ dyes.T)
        if name in STILLS:
            yield "Kodak-SG-out", name, film, meter.density(amounts)
        else:
            yield "Fuji-SG-full", None, film, meter.density(amounts)


def project(features, coefficients):
    design = np.column_stack((np.ones(len(features)), features.reshape(-1, 9)))
    return (design @ coefficients).reshape(-1, 9, 3)


def models(directory, matrix, icc):
    """The same evidence, projected by the camera fit and the scanner-specific fits."""

    def load(path):
        return np.frombuffer(path.read_bytes(), "<f8")

    camera = load(scanner.SCAN / "characterization.f64").reshape(10, 7, 27)[:, 3]
    srgb = rows(np.linalg.inv(srgb_to_ap1(D65)))
    yield "camera-srgb", project(np.broadcast_to(srgb, matrix.shape), camera)
    yield "camera-matrix", project(matrix, camera)
    yield "camera-icc", project(broadband.to_ap1(icc), camera)
    generic = load(directory / "broadband-generic.f64").reshape(9, 3)
    yield "generic", np.broadcast_to(generic, (len(matrix), 9, 3))
    # One random cycle, shared between both evidence types. The lamp stays fixed.
    permutation = np.random.default_rng(349).permutation(len(matrix))
    wrong = np.roll(permutation, 1)[np.argsort(permutation)]
    for label, evidence in [("matrix", matrix), ("icc", icc)]:
        fit = load(directory / f"broadband-{label}.f64").reshape(10, 27)
        model = project(evidence, fit)
        yield label, model
        yield label + "-wrong", model[wrong]


def recover(measured, model):
    # Check the same extrapolation limits as Scanner::new before scoring a fit.
    linear, squares, products = np.split(model, 3, axis=1)
    slope = np.linalg.inv(linear)
    terms = np.concatenate([slope, 2 * squares @ slope, products @ slope], axis=1)
    if not (
        (np.linalg.det(linear) > 1e-8).all()
        and (linear.sum(1) > 0).all()
        and (abs(terms) <= 100).all()
    ):
        raise ValueError("scanner outside characterization range")
    return np.stack([inverse(d, m) for d, m in zip(measured, model, strict=True)])


def film_basis():
    """Read the installed columns as row-vector operators, not a second fit."""
    source = (ROOT / "crates/core/src/processing/film_basis.rs").read_text()

    def matrix(name):
        block = source.split(f"const {name}: DMat3 = DMat3::from_cols(")[1].split(";")[0]
        columns = re.findall(r"DVec3::new\(([^)]+)\)", block)
        return np.array([c.strip().rstrip(",").split(",") for c in columns], float).reshape(3, 3)

    return matrix("K_DENSITY"), matrix("K_TO_AP1")


def balance(ratio, limit):
    # Use available manual settings even where the picker would abstain.
    coordinates = np.log(ratio) @ OPPONENT.T
    limited = (abs(coordinates) > limit).any(-1)
    return np.exp(coordinates.clip(-limit, limit) @ OPPONENT), limited


def positive(density, basis):
    records = (density @ basis[0]).clip(0)
    # The default (zero shoulder) curve continues in transmission at 65536.
    # A mismatched transform can push a single record past that join.
    tail = 65536
    join = COLOUR.density(tail)
    power = np.minimum(records, join) * (np.log(10) * COLOUR.toe / COLOUR.gamma)
    light = COLOUR.knee * np.expm1(power) ** (1 / COLOUR.toe)
    slope = tail * (1 + (COLOUR.knee / tail) ** COLOUR.toe) / COLOUR.gamma
    high = records >= join
    light[high] = tail - slope * np.expm1((join - records[high]) * np.log(10))
    return light @ basis[1]


def placement(rgb):
    """Bradford Film WB, then exposure taking the chosen patch to 18% luminance."""
    neutral = rgb[..., -1:, :] @ CONES
    if np.any(neutral <= 0):
        raise ValueError("invalid Bradford response on neutral")
    wb, limited = balance(CONES.sum(0) / neutral, 1.5)
    y = (neutral * wb) @ np.linalg.solve(CONES, AP1[1])
    if np.any(abs(np.log2(GRAY / y)) > 16):
        raise ValueError("neutral outside exposure range")
    return wb * (GRAY / y)[..., None], limited


def scores(estimate, truth, basis, display):
    """Patch statistics per system; fit and score both positives symmetrically."""
    gap = estimate - truth
    absolute = abs(gap[:, :-1]).max(-1)
    relative = abs(gap[:, :-1] - gap[:, -1:]).max(-1)

    def lab(rgb, gain):
        placed = ((rgb[..., :-1, :] @ CONES) * gain) @ np.linalg.inv(CONES)
        linear = display(placed.clip(0, 1024)).clip(0, 1)
        return 100 * np.cbrt(linear @ bake.RGB_LMS) @ bake.LMS_OKLAB

    def distance(a, b):
        return np.median(np.linalg.norm(a - b, axis=-1), axis=-1)

    def adjusted(density):
        anchor = density[..., -1:, :]
        if np.any(anchor < 1e-6):
            raise ValueError("neutral must have positive density spans")
        slopes, limited = balance(anchor, 1)
        rgb = positive(density / slopes, basis)
        gain, wb_limited = placement(rgb)
        return lab(rgb, gain), limited | wb_limited

    reference = positive(truth, basis)
    gain, reference_wb_limited = placement(reference)
    target = lab(reference, gain)
    rgb = positive(estimate, basis)
    wb_gain, wb_limited = placement(rgb)
    adjusted_target, reference_gamma_limited = adjusted(truth)
    if np.any(reference_wb_limited | reference_gamma_limited):
        raise ValueError("reference neutral exceeds the manual controls")
    adjusted_lab, gamma_limited = adjusted(estimate)
    return np.column_stack(
        [
            np.median(absolute, axis=-1),
            np.percentile(absolute, 95, axis=-1),
            np.median(relative, axis=-1),
            distance(lab(rgb, gain), target),
            distance(lab(rgb, wb_gain), target),
            distance(adjusted_lab, adjusted_target),
            wb_limited,
            gamma_limited,
        ]
    )


def summarize(lamp, results):
    controls = {"generic": "camera-srgb", "matrix": "camera-matrix", "icc": "camera-icc"}
    for (group, label), entries in results.items():
        values = np.concatenate(entries)
        if not np.isfinite(values).all():
            raise ValueError(f"nonfinite scores for {lamp} {group} {label}")
        means = values[:, :-2].mean(0)
        counts = values[:, -2:].sum(0).astype(int)
        wins = ["", ""]
        if label in controls:
            camera = np.concatenate(results[group, controls[label]])
            wins = np.count_nonzero(values[:, [0, 5]] < camera[:, [0, 5]], axis=0)
        yield [lamp, group, label, len(values), *(f"{v:.5f}" for v in means), *counts, *wins]


def report(root, apd, fits):
    basis = film_basis()
    display = bake.transform(False)
    _, _, patches = athanor.chart(root, "HR-1")
    films = list(negatives(root, apd))
    yield [
        "lamp",
        "negative",
        "model",
        "cases",
        "median_apd",
        "p95_apd",
        "neutral_apd",
        "fixed_ok",
        "wb_ev_ok",
        "gamma_wb_ev_ok",
        "wb_limited",
        "gamma_wb_limited",
        "apd_wins",
        "gamma_wb_ev_wins",
    ]
    for lamp in ("D65", "LED-V1", "FL11"):
        sensors = triangles() * illuminant(lamp)[:, None]
        sensors /= sensors.sum(1, keepdims=True)
        matrix = broadband.matrix_rows(sensors, patches, illuminant("D65"))
        icc = broadband.local_rows(sensors, broadband.medium("2393"))
        results = defaultdict(list)
        for group, omit, transmission, truth in films:
            measured = scanner.density(transmission, sensors).clip(0, 38)
            directory = fits / omit if omit else fits
            for label, model in models(directory, matrix, icc):
                estimate = recover(measured, model)
                results[group, label].append(scores(estimate, truth, basis, display))
        yield from summarize(lamp, results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("athanor", type=Path)
    parser.add_argument("--apd", type=Path, required=True)
    parser.add_argument("--fits", type=Path, required=True, help="broadband output with --holdouts")
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            results = list(report(args.athanor, read_apd(args.apd), args.fits))
    except (
        OSError,
        ValueError,
        FloatingPointError,
        KeyError,
        IndexError,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))
    csv.writer(sys.stdout, lineterminator="\n").writerows(results)


if __name__ == "__main__":
    main()
