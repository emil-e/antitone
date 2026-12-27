"""Status A and M transmission density on the supplied spectral support."""

import json
from pathlib import Path

import numpy as np

PRODUCTS = Path(__file__).resolve().parents[2] / "assets/materials/measurements/densitometry.json"


def density_weights(wavelengths, status):
    products = json.loads(PRODUCTS.read_bytes())["statuses"][status]
    rows = []
    for channel in ("red", "green", "blue"):
        curve = products[channel]
        samples = curve["samples"]
        axis = curve["start_nm"] + 10 * np.arange(len(samples))
        # ISO 5-3 gives log products, with slopes per nm beyond the printed range.
        left, right = curve["slopes"]
        log = np.interp(wavelengths, axis, samples)
        log += left * np.minimum(wavelengths - axis[0], 0)
        log += right * np.maximum(wavelengths - axis[-1], 0)
        rows.append(10 ** (log - 5))
    weights = np.array(rows)
    return weights / weights.sum(axis=1, keepdims=True)


def read_density(spectra, weights):
    return -np.log10(10**-spectra @ weights.T)
