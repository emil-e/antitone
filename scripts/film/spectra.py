"""Scalar film-exposure lookup for offline fitting and spectral evaluation.

Adapted from Andrea Volpato's spektrafilm (GPLv3), including Johannes Hanika's
irradiance lookup. See assets/spektrafilm for sources, licenses and data terms.
"""

import json
import zlib

import numpy as np


def load_catalogue(directory):
    def unpack(name):
        return zlib.decompress((directory / name).read_bytes())

    catalogue = json.loads(unpack("catalog.json.z"))
    if catalogue["schema"] != 2 or catalogue["wavelengths"] != 81:
        raise ValueError("expected schema 2 colour materials sampled at 380:5:780 nm")
    size = catalogue["spectra_size"]
    irradiance = np.frombuffer(unpack("irradiance_xy_tc.f16.z"), "<f2").reshape(size, size, 81)
    remaps = {
        key: np.frombuffer(unpack(filename), "<f8").reshape(size, size, 2)
        for key, filename in catalogue["remap"].items()
    }
    return catalogue, irradiance, remaps


def mitchell(distance):
    x = abs(distance)
    if x < 1:
        return ((7 * x - 12) * x * x + 16 / 3) / 6
    if x < 2:
        return (((-7 / 3 * x + 12) * x - 20) * x + 32 / 3) / 6
    return 0.0


def sample_xyz(xyz, remap, lookup):
    """Interpolate either spectra or their linear projections on film layers."""
    size = len(remap)

    def remapped(i, j):
        a, b = remap[i, j].clip(0, 1) * (size - 1)
        ia, ib = min(int(a), size - 2), min(int(b), size - 2)
        lo = lookup(ia, ib)
        hi = lookup(ia + 1, ib)
        left = lo + (lookup(ia, ib + 1) - lo) * (b - ib)
        right = hi + (lookup(ia + 1, ib + 1) - hi) * (b - ib)
        return left + (right - left) * (a - ia)

    return interpolate(xyz, size, remapped)


def sample_table(xyz, table):
    """The projected stock table already incorporates the input gamut mapping."""
    return interpolate(xyz, len(table), lambda i, j: table[i, j])


def interpolate(xyz, size, sample):
    total = sum(xyz)
    x, y = xyz[0] / total, xyz[1] / total
    u, v = np.clip([(1 - x) ** 2, y / max(1 - x, 1e-10)], 0, 1) * (size - 1)
    iu, iv = min(int(u), size - 2), min(int(v), size - 2)

    def reflect(i):
        return min(abs(i), 2 * (size - 1) - i)

    weighted = []
    for i in range(-1, 3):
        for j in range(-1, 3):
            weight = mitchell(float(u) - iu - i) * mitchell(float(v) - iv - j)
            weighted.append((sample(reflect(iu + i), reflect(iv + j)), weight))
    norm = sum(weight for _, weight in weighted)
    # Python 3.12's compensated float sum matters for the fitted scanner curvature.
    return np.array(
        [
            sum(float(value[c]) * (weight / norm) for value, weight in weighted) * total
            for c in range(len(weighted[0][0]))
        ]
    )
