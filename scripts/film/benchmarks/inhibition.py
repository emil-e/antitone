"""Compare directional development with camera densities of photographed charts.

See studies/interlayer-inhibition for frame selection, provenance and limits.
"""

import argparse
import csv
import json
from pathlib import Path
import sys

import numpy as np
from scipy.optimize import minimize_scalar

from ..fit import Observation
from ..materials import LIBRARY, read
from ..projection import standards
from .athanor import SERIES, WAVELENGTHS, chart, checked, frames, lamp

MODELS = {"off": None, "S2": 2, "S3": 3, "S4": 4}


def develop(response, h, multiplier):
    """Scale donor load on red and green receivers. None bypasses inhibition."""
    axis = response["log_exposure"]
    curves = np.asarray(response["density_curves"]).T
    shifted = h.copy()
    if multiplier is not None:
        for donor, receiver, coefficient in (
            (0, 1, 0.30),
            (1, 0, 0.30),
            (1, 2, 0.25),
            (2, 0, 0.10),
            (2, 1, 0.30),
        ):
            curve = curves[donor]
            slope = np.interp(0.5, axis, curve) - np.interp(-0.5, axis, curve)
            actual = np.interp(h[:, donor], axis, curve)
            matched = np.interp(h[:, receiver], axis, curve)
            if receiver == 2:
                load = 0.5 * np.maximum(actual - matched, 0)
            else:
                load = multiplier * actual
            share = np.divide(
                matched, matched + load, out=np.zeros_like(matched), where=matched > 0
            )
            shifted[:, receiver] += (matched - actual) * share * coefficient / slope
    return np.column_stack([np.interp(x, axis, c) for x, c in zip(shifted.T, curves, strict=True)])


def separation(density):
    """Remove constant channel offsets, then each patch's common density."""
    centered = density - density.mean(axis=0)
    return centered - centered.mean(axis=1, keepdims=True)


def score_frame(response, meter, h, observed, grey, colour):
    target = observed[colour]
    signal = separation(target)

    def predict(samples, offset, multiplier):
        return meter.density(develop(response, h[samples] + offset, multiplier))

    def place(multiplier):
        def error(offset):
            return np.mean((predict(grey, offset, multiplier) - observed[grey]) ** 2)

        fit = minimize_scalar(error, bounds=(-2, 2), method="bounded")
        if not fit.success:
            raise ValueError(f"grey exposure fit failed: {fit.message}")
        return fit.x

    fixed = place(None)
    rows = []
    for multiplier in MODELS.values():
        predicted = predict(colour, fixed, multiplier)
        refit = predicted if multiplier is None else predict(colour, place(multiplier), multiplier)
        separated = separation(predicted)
        rows.append(
            [
                np.mean((predicted - target) ** 2),
                np.mean((separated - signal) ** 2),
                np.mean((refit - target) ** 2),
                np.sum(signal * separated) / np.sum(signal**2),
            ]
        )
    return np.array(rows)


def evaluate(root):
    camera = checked(
        root / "data/camera/Sony_ILCE-7M4_380_780_5.json",
        "d1e42f0c26a968a245b1dd0e8ee09628156e6283a9d344b9558de6b393ab662c",
    )
    css = json.loads(camera)["spectral_data"]["data"]["main"]
    led = lamp(root, "LED")
    scanner = led[:, None] * np.array([css[str(nm)] for nm in WAVELENGTHS])
    reference = standards()
    y, d55 = reference[:, 2], reference[:, 4]
    lights = {"LED": led, "GE": lamp(root, "GE"), "D55": d55}
    for (stock, test, source), series in SERIES.items():
        material = read(LIBRARY / "negative" / f"kodak_{stock}.json")
        response = material["response"]
        calibration = material["calibration"]
        if calibration["illuminant"] != "D55":
            raise ValueError(f"{stock}: expected a D55 grey reference")
        names, chroma, patches = chart(root, test)
        colour = chroma >= 4
        grey = ~colour if test == "HR-1" else np.isin(names, ["45", "55", "65", "75", "85", "95"])

        light = lights[source]
        light = light * ((d55 @ y) / (light @ y))
        bare = np.asarray(response["sensitivity"])
        anchor = (0.18 * d55) @ bare
        h = np.log10((patches * light) @ bare / anchor * calibration["grey"])

        base = 10 ** -np.asarray(response["base"]) * response["support"]
        meter = Observation(scanner * base[:, None], np.asarray(response["dyes"]))
        scores = [
            score_frame(response, meter, h, observed, grey, colour)
            for observed in frames(root, series, names)
        ]
        yield f"{stock}/{test}/{source}", np.stack(scores)


def report(groups):
    scores = dict(groups)
    scores["all"] = np.concatenate(list(scores.values()))
    yield [
        "series",
        "frames",
        "model",
        "rms_od",
        "separation_rms_od",
        "refit_rms_od",
        "median_gain",
    ]
    for name, group in scores.items():
        rms = np.sqrt(group[:, :, :3].mean(axis=0))
        gain = np.median(group[:, :, 3], axis=0)
        for model, values, slope in zip(MODELS, rms, gain, strict=True):
            yield [name, len(group), model, *(f"{v:.6f}" for v in values), f"{slope:.6f}"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("athanor", type=Path, help="pinned Athanor checkout containing data/")
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            csv.writer(sys.stdout, lineterminator="\n").writerows(report(evaluate(args.athanor)))
    except (OSError, ValueError, FloatingPointError, KeyError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
