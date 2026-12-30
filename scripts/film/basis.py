"""Fit the film basis from moments or refine it on measured chart brackets."""

import argparse
import json
from pathlib import Path
from zipfile import BadZipFile

import numpy as np
from scipy.optimize import minimize

from .fit import STOCK_SEEDS
from .inputs import archive, array

# Acquisition, formation variant, stock, all hues then eight sectors, metric,
# and the Gram matrix of twelve derivatives and the unperturbed residual.
STOCKS = sorted(STOCK_SEEDS)
MOMENTS = (3, 6, len(STOCKS), 9, 2, 13, 13)
S4_MOMENTS = (3, 2, *MOMENTS[2:])


def displacement(moments, kodak):
    """Solve for two changes per row, retaining both matrices' response to grey."""
    # Normalize chromatic and log-luminance errors separately over this fit's stocks.
    scale = moments[:, :, :, 0].mean((0, 1, 2))[:, -1, -1]
    if np.any(scale <= 0):
        raise ValueError("each metric needs positive reference error")
    normalized = moments / scale[:, None, None]
    overall = normalized[:, :, :, 0].mean((0, 1, 2, 3))

    # Hues are safeguards, not equally weighted substitutes for the overall loss.
    # Limit regressions separately by acquisition, formation, family and hue.
    families = np.stack(
        [normalized[:, :, mask].mean(2) for mask in (~kodak, kodak) if mask.any()], axis=2
    )
    bounds = families[:, :, :, 1:].mean(-3).reshape(-1, 13, 13)
    quadratic, linear = bounds[:, :12, :12], bounds[:, :12, 12]

    # The full squared row change is u² + (u+v)² + v². Penalize the mean
    # squared displacement of all 18 coefficients in units of 0.1.
    penalty = np.kron(np.eye(6), [[2, 1], [1, 2]]) / 18 / 0.1**2
    system = overall[:12, :12] + 0.1 * penalty
    gradient = overall[-1, :12]

    def objective(x):
        return x @ system @ x + 2 * gradient @ x

    def slack(x):
        return 0.01 - np.sum((quadratic @ x + 2 * linear) * x, axis=1)

    result = minimize(
        objective,
        np.zeros(12),
        jac=lambda x: 2 * (system @ x + gradient),
        method="SLSQP",
        constraints={"type": "ineq", "fun": slack, "jac": lambda x: -2 * (quadratic @ x + linear)},
        options={"maxiter": 250, "ftol": 1e-10},
    )
    if not result.success or not np.all(slack(result.x) >= -1e-6):
        raise ValueError(f"no feasible film-basis fit: {result.message}")
    return result.x


def validate_moments(moments):
    if not np.array_equal(moments, moments.swapaxes(-2, -1)):
        raise ValueError("expected symmetric residual moments")
    spectrum = np.linalg.eigvalsh(moments)
    if np.any(spectrum[..., 0] < -1e-10 * spectrum[..., -1]):
        raise ValueError("expected positive semidefinite residual moments")


def fit_basis(moments, s4, reference):
    validate_moments(moments)
    validate_moments(s4)
    kodak = np.array([name.startswith("kodak_") for name in STOCKS])

    # Pooling the banks would change both normalization and hue constraints.
    # Restrain the shared shift, not the relative stock preference, to limit
    # the hue rotation of saturated reds.
    joint = displacement(moments, kodak)
    directional = displacement(s4, kodak)
    individual = np.stack(
        [displacement(s4[:, :, i : i + 1], kodak[i : i + 1]) for i in range(len(STOCKS))]
    )
    preference = individual[kodak].mean(0) - individual.mean(0)
    change = joint + 0.25 * (directional - joint) + preference
    rows = change.reshape(2, 3, 2)
    return reference + np.stack([rows[..., 0], -rows.sum(-1), rows[..., 1]], axis=-1)


def candidates(path):
    with archive(path) as data:
        moments = array(data, "moments", MOMENTS)
        s4 = array(data, "s4", S4_MOMENTS)
        reference = array(data, "reference", (2, 3, 3))

    return matrix_files(fit_basis(moments, s4, reference))


def matrix_files(pair):
    density, exposure = pair
    if any(np.linalg.matrix_rank(m) != 3 for m in (density, exposure)):
        raise ValueError("fitted film-record basis is singular")
    return {
        "film-basis.json": {"density": density.tolist(), "exposure": exposure.tolist()},
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--moments", type=Path, help="NPZ of moments, s4 and reference")
    source.add_argument("--charts", type=Path, help="NPZ of restrained seed and real chart series")
    parser.add_argument("--output", type=Path, required=True, help="fresh candidate directory")
    args = parser.parse_args(argv)
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            if args.charts:
                from .charts import fit_charts

                files = matrix_files(fit_charts(args.charts))
            else:
                files = candidates(args.moments)
        args.output.mkdir(parents=True)
        for name, matrices in files.items():
            text = json.dumps(matrices, indent=2, allow_nan=False)
            (args.output / name).write_text(text + "\n", encoding="utf-8")
    except (
        ValueError,
        KeyError,
        OSError,
        EOFError,
        BadZipFile,
        FloatingPointError,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
