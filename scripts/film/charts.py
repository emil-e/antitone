"""Refine the restrained film basis against measured still-negative brackets."""

from collections import Counter

import numpy as np
from scipy.optimize import least_squares

from scripts.spektrafilm.characteristic import COLOUR, GRAY

from .inputs import archive, array

# Row-vector D65 XYZ → Oklab a,b × 100.
CONE = np.array(
    [
        [0.819022442647055, 0.36190626005289, -0.128873781520987],
        [0.0329836558550745, 0.929286860353695, 0.0361446656633943],
        [0.04817719382823899, 0.264239527682361, 0.63354782846943],
    ]
).T
AB = (
    np.array(
        [
            [1.9779984951, -2.428592205, 0.4505937099],
            [0.0259040371, 0.7827717662, -0.808675766],
        ]
    ).T
    * 100
)


def series(bank, prefix, bradford, xyz):
    """Build residuals for one chart photographed at one or more exposures."""

    def mask(name, shape):
        values = array(bank, prefix + name, shape)
        if not np.isin(values, [0, 1]).all() or not values.any():
            raise ValueError(f"{prefix}{name}: expected a nonempty binary selection")
        return values.astype(bool)

    shape = bank[prefix + "density"].shape
    if len(shape) != 3 or shape[-1] != 3:
        raise ValueError("expected frame × patch × RGB densities")
    frames, patches, _ = shape
    density = array(bank, prefix + "density", shape)
    target = array(bank, prefix + "target", (patches, 3))
    placement = mask("placement", (patches,))
    supported = mask("supported", (frames, patches))
    valid = mask("valid", (frames, patches))
    if (supported & ~valid).any():
        raise ValueError("supported patches must be valid")

    count = len(bank[prefix + "bins"])
    bins = array(bank, prefix + "bins", (count, patches))
    interpolate = array(bank, prefix + "interpolate", (patches, count))
    i, j = np.triu_indices(frames, 1)
    pairs = supported[i] & supported[j]
    weak = valid[i] & valid[j] & ~pairs
    inverse = np.linalg.inv(bradford)
    luminance = xyz[:, 1]

    def ab(p):
        scale = GRAY / (p @ luminance).clip(1e-8)
        return np.cbrt(p @ xyz @ CONE * scale[..., None]) @ AB

    target_ab = ab(target)

    def errors(matrices):
        records = (density @ matrices[0].T).clip(0)
        light = COLOUR.knee * np.expm1(records * (np.log(10) * COLOUR.toe / COLOUR.gamma)) ** (
            1 / COLOUR.toe
        )
        positive = light @ matrices[1].T
        grey = positive[:, placement].mean(1, keepdims=True)
        gain = GRAY * bradford.sum(0) / (grey @ bradford)
        placed = ((positive @ bradford) * gain) @ inverse

        # Compare each colour with the measured grey trajectory at the same
        # scene luminance, so this fit does not try to repair the tone curve.
        y = np.log2((placed @ luminance).clip(1e-8))
        relative = y - (y @ bins.T) @ interpolate.T
        residual = np.concatenate([ab(placed) - target_ab, relative[..., None]], -1)
        drift = residual[i] - residual[j]
        return residual[supported], drift[pairs], drift[weak, :2]

    return errors


def shifted(seed, parameters):
    """One zero-sum row per matrix: fixed neutral response and channel differences."""
    u, v = parameters.reshape(2, 2).T
    return seed + np.stack([u, -u - v, v], axis=1)[:, None, :]


def refine(seed, observations):
    # Equal weight by stock, then series. Normalize each metric to the seed's
    # RMS, counting a,b together. Unsupported pairs only guard colour drift.
    counts = Counter(stock for stock, _ in observations)
    cases = [(fn, 1 / (len(counts) * counts[stock])) for stock, fn in observations]
    baseline = [(fn(seed), weight) for fn, weight in cases]
    gains = []
    for group, importance in enumerate([0.5, 0.5, 0.25]):
        energy = sum(
            weight * np.mean(rows[group] ** 2, axis=0)
            for rows, weight in baseline
            if len(rows[group])
        )
        if np.isscalar(energy):
            gains.append(0.0)
            continue
        energy[:2] = energy[:2].sum()
        if np.any(energy <= 0):
            raise ValueError("cannot normalize a zero-error chart metric")
        gains.append(np.sqrt(importance) / np.sqrt(energy))

    def loss(parameters):
        matrices = shifted(seed, parameters)
        terms = [np.sqrt(0.5 / 18) * (matrices - seed).ravel() / 0.1]
        for fn, weight in cases:
            for rows, gain in zip(fn(matrices), gains, strict=True):
                if len(rows):
                    terms.append((rows * gain * np.sqrt(weight / len(rows))).ravel())
        return np.concatenate(terms)

    result = least_squares(loss, np.zeros(4), max_nfev=100)
    if not result.success:
        raise ValueError(f"chart refinement failed: {result.message}")
    return shifted(seed, result.x)


def fit_charts(path):
    with archive(path) as bank:
        seed = array(bank, "seed", (2, 3, 3))
        bradford = array(bank, "ap1_to_bradford", (3, 3))
        xyz = array(bank, "ap1_to_xyz_d65", (3, 3))
        observations = []
        for key in bank.files:
            if key.endswith("/density"):
                stock, name, _ = key.split("/")
                observations.append((stock, series(bank, f"{stock}/{name}/", bradford, xyz)))
        if not observations:
            raise ValueError("expected measured chart densities")
    return refine(seed, observations)
