"""Fit print dye gains from a measured wedge independently of the print readout."""

import numpy as np
from scipy.optimize import least_squares

from .densitometry import density_weights, read_density


def fit_dye_scale(response, samples):
    """Fit CMY gains, not independent RGB exposure offsets or scanner colours."""
    axis = response["log_exposure"]
    curves = np.asarray(response["density_curves"])
    base = np.asarray(response["base"], dtype=float)
    dyes = np.asarray(response["dyes"], dtype=float)
    if not np.all(np.diff(curves, axis=0) >= 0):
        raise ValueError("print calibration requires monotone dye amounts")

    # The dye spectra stop before the end of the observer grid. Exclude
    # unsupported bands from both the patch and the reference transmission.
    support = np.isfinite(dyes).all(axis=1) & np.isfinite(base)
    weights = density_weights(np.arange(380, 781, 5)[support], "A")
    x, observed = samples[:, 0], samples[:, 1:]

    def residual(parameters):
        # The chart's log H origin is not the printer's grey placement.
        amounts = np.column_stack([np.interp(x + parameters[0], axis, c) for c in curves.T])
        spectra = base[support] + (amounts * parameters[1:]) @ dyes[support].T
        return (read_density(spectra, weights) - observed).ravel()

    fit = least_squares(residual, [0, 1, 1, 1], bounds=([-np.inf, 0, 0, 0], np.inf))
    if not fit.success or np.max(np.abs(fit.fun)) > 0.035:
        raise ValueError("print response does not reproduce the Status A wedge")

    return fit.x[1:].round(4).tolist()
