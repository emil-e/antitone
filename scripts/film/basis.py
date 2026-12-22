"""Fit the still-film density and linear-light matrices from residual moments."""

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


def fit_basis(moments, reference):
    if not np.array_equal(moments, moments.swapaxes(-2, -1)):
        raise ValueError("expected symmetric residual moments")
    spectrum = np.linalg.eigvalsh(moments)
    if np.any(spectrum[..., 0] < -1e-10 * spectrum[..., -1]):
        raise ValueError("expected positive semidefinite residual moments")

    kodak = np.array([name.startswith("kodak_") for name in STOCKS])
    joint = displacement(moments, kodak)
    individual = np.stack(
        [displacement(moments[:, :, i : i + 1], kodak[i : i + 1]) for i in range(len(STOCKS))]
    )
    # Shift the constrained joint fit by the Kodak family's relative preference,
    # not by a second joint fit or a constraint on the final pair.
    change = joint + individual[kodak].mean(0) - individual.mean(0)
    rows = change.reshape(2, 3, 2)
    return reference + np.stack([rows[..., 0], -rows.sum(-1), rows[..., 1]], axis=-1)


def candidates(path):
    with archive(path) as data:
        moments = array(data, "moments", MOMENTS)
        reference = array(data, "reference", (2, 3, 3))

    density, exposure = fit_basis(moments, reference)
    inverse_density, inverse_exposure = np.linalg.inv(reference)
    if any(np.linalg.matrix_rank(m) != 3 for m in (density, exposure)):
        raise ValueError("fitted film-record basis is singular")
    return {
        "film-basis.json": {"density": density.tolist(), "exposure": exposure.tolist()},
        "records-input.json": {
            "density": inverse_density.tolist(),
            "exposure": inverse_exposure.tolist(),
            "basis": exposure.tolist(),
        },
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--moments", type=Path, required=True, help="NPZ of moments and reference")
    parser.add_argument("--output", type=Path, required=True, help="fresh candidate directory")
    args = parser.parse_args(argv)
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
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
