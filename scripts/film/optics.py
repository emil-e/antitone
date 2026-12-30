"""Shared donor optics for scanner characterization and reference printing."""

import numpy as np

from .fit import WAVELENGTH
from .inputs import archive, array

STILLS = (
    "kodak_ektar_100",
    "kodak_gold_200",
    "kodak_portra_160",
    "kodak_portra_400",
    "kodak_portra_800",
    "kodak_ultramax_400",
)
VISION3 = ("5203", "5207", "5213", "5219")


def adjusted(dyes, mid, support):
    """Match the still film's net midscale spectrum without assigning it dye amounts."""
    # The relative dye plots do not determine their individual concentrations.
    # Fit a positive mixture, then correct its residual by one common spectral
    # gain, preserving the ratios between the three dyes at each wavelength.
    samples = dyes[support]
    amounts, _, rank, _ = np.linalg.lstsq(samples, mid[support], rcond=None)
    mixture = samples @ amounts
    if rank != 3 or np.any(amounts <= 0) or np.any(mixture <= 0):
        raise ValueError("cannot represent midscale with a positive dye mixture")
    matched = samples * (mid[support] / mixture)[:, None]
    return np.stack([np.interp(WAVELENGTH, WAVELENGTH[support], band) for band in matched.T], 1)


def donors(path):
    """Cross the still sheets with each independent set of relative dye curves."""
    shape = (len(WAVELENGTH), 3)
    with archive(path) as bank:
        dyes = [array(bank, name, shape) for name in VISION3]
        for name in STILLS:
            base, mid, mask = array(bank, name, shape).T
            support = mask == 1
            if not np.all(support | (mask == 0)) or support.sum() < 3:
                raise ValueError(f"{name}: expected a binary mask of measured wavelengths")
            if np.any(base[support] < 0) or np.any(mid[support] <= 0):
                raise ValueError(f"{name}: expected nonnegative base and positive net midscale")
            for curves in dyes:
                yield name, base, adjusted(curves, mid, support), support
