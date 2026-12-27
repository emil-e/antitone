"""Recover negative dye amounts from daylight Status M readings and film spectra."""

import numpy as np
from scipy.optimize import isotonic_regression

from .densitometry import density_weights, read_density

WAVELENGTHS = np.arange(380, 781, 5)
VISIBLE = (WAVELENGTHS >= 400) & (WAVELENGTHS <= 700)


def sensitivity(chart):
    response = np.zeros((len(WAVELENGTHS), 3))
    for channel, name in enumerate(("red", "green", "blue")):
        curve = chart[name]
        start, remainder = divmod(curve["start_nm"] - WAVELENGTHS[0], 5)
        # Gold's red trace drops below the chart between two visible sections.
        values = np.asarray([0 if x is None else 10.0**x for x in curve["log_sensitivity"]])
        if (
            chart["step_nm"] != 5
            or remainder
            or start < 0
            or start + len(values) > len(response)
            or not np.isfinite(values).all()
            or not values.any()
        ):
            raise ValueError(f"invalid {name} sensitivity on the 380:5:780 nm grid")
        response[start : start + len(values), channel] = values
    return response


def neutral_spectra(chart):
    neutral = np.asarray(chart["neutral"], dtype=float)
    if (
        neutral.shape != (VISIBLE.sum(), 2)
        or not np.isfinite(neutral).all()
        or np.any(neutral[:, 0] < 0)
        or np.any(neutral[:, 1] <= neutral[:, 0])
    ):
        raise ValueError("invalid minimum or midscale spectrum at 400:5:700 nm")
    return neutral.T


def donor_basis(donor, net, anchors):
    """Match the neutral spectrum, then define the records by OD at three wavelengths."""
    samples = np.asarray(donor["dyes"])
    if samples.shape != (60, 3) or not np.isfinite(samples).all():
        raise ValueError("expected three dye spectra at 405:5:700 nm")
    dyes = np.zeros((len(WAVELENGTHS), 3))
    dyes[VISIBLE] = np.vstack([samples[0], samples])  # Hold 405 nm at 400 nm.
    amounts, _, rank, _ = np.linalg.lstsq(dyes[VISIBLE], net, rcond=None)
    mixture = dyes[VISIBLE] @ amounts
    if rank != 3 or np.any(amounts <= 0) or np.any(mixture <= 0):
        raise ValueError("donor dyes cannot represent a positive neutral mixture")
    dyes[VISIBLE] *= (net / mixture)[:, None]

    # The common gain preserved donor proportions at each wavelength.
    # Changing coordinates preserves the spectral span, not the response to S4.
    if len(anchors) != 3 or not all(nm in WAVELENGTHS[VISIBLE] for nm in anchors):
        raise ValueError("expected three dye anchors on the visible grid")
    reference = dyes[np.searchsorted(WAVELENGTHS, anchors)]
    if not np.all(np.diff(anchors) < 0) or np.linalg.matrix_rank(reference) != 3:
        raise ValueError("expected independent red, green and blue anchors")
    return dyes @ np.linalg.inv(reference)


def align_midscale(axis, readings, target):
    """Translate the characteristic curves to share the mean midscale exposure."""
    if np.any(np.diff(readings, axis=0) <= 0) or not np.all(
        (readings[0] < target) & (target < readings[-1])
    ):
        raise ValueError("midscale registration needs increasing curves crossing the neutral")
    crossings = np.array([np.interp(y, c, axis) for y, c in zip(target, readings.T, strict=True)])
    shifts = crossings - crossings.mean()

    # Hold the toe and continue the last tenth of a log unit's slope where
    # registration moves one channel beyond the common measured interval.
    aligned = []
    for curve, shift in zip(readings.T, shifts, strict=True):
        x = axis + shift
        slope = (curve[-1] - curve[-11]) / (axis[-1] - axis[-11])
        aligned.append(np.interp(x, axis, curve) + np.maximum(x - axis[-1], 0) * slope)
    return np.column_stack(aligned)


def invert_status_m(target, base, dyes, weights):
    """Newton solve in transmission: the Jacobian averages each dye under transmitted light."""
    amounts = np.zeros_like(target)
    for _ in range(8):
        transmission = 10 ** -(base + amounts @ dyes.T)
        flux = transmission @ weights.T
        jacobian = np.einsum("ij,kj,jl->ikl", transmission, weights, dyes) / flux[:, :, None]
        residual = -np.log10(flux) - target
        amounts -= np.linalg.solve(jacobian, residual[:, :, None])[:, :, 0]
    recovered = read_density(base + amounts @ dyes.T, weights)
    if not np.allclose(recovered, target, atol=1e-8, rtol=0):
        raise ValueError("could not invert the Status M readings")
    # Gold has a small dip near the toe. Keep the least-squares monotone
    # response instead of introducing a reversal or clipping the blue curve early.
    return np.column_stack([isotonic_regression(c).x.clip(0) for c in amounts.T])


def negative_response(chart, registration, minimum, midscale, dyes):
    readings = np.asarray(chart["status_m"], dtype=float)
    if (
        readings.ndim != 2
        or readings.shape[1] != 3
        or len(readings) < 11
        or not np.isfinite(readings).all()
    ):
        raise ValueError("invalid RGB Status M readings")
    base = np.zeros(len(WAVELENGTHS))
    base[VISIBLE] = minimum
    weights = density_weights(WAVELENGTHS[VISIBLE], "M")
    axis = chart["start_log_h"] + np.arange(len(readings)) * 0.01
    if not axis[0] < chart["reference_log_h"] < axis[-1]:
        raise ValueError("grey reference outside the characteristic curve")
    if registration == "midscale":
        readings = align_midscale(axis, readings, read_density(midscale, weights))
    elif registration != "printed":
        raise ValueError(f"unknown Status M registration: {registration}")

    # Sample the measured range every 0.05 log H. Beyond it, approach zero
    # on the dark side and taper the measured highlight slope exponentially.
    axis = axis[::5] - chart["reference_log_h"]
    amounts = invert_status_m(readings[::5], base[VISIBLE], dyes[VISIBLE], weights)
    slope = (amounts[-1] - amounts[-3]) / (axis[-1] - axis[-3])
    distance = np.arange(1, 201) * 0.01
    shoulder = amounts[-1] + slope * 0.35 * (1 - np.exp(-distance[:, None] / 0.35))
    curves = np.vstack([np.zeros(3), amounts, shoulder])
    axis = np.r_[axis[0] - 0.2, axis, axis[-1] + distance]
    if np.any(base + dyes.clip(max=0) @ curves[-1] < 0):
        raise ValueError("negative optical density within the dye range")
    if not all(np.interp(0.5, axis, c) > np.interp(-0.5, axis, c) for c in curves.T):
        raise ValueError("S4 requires positive midscale slopes")
    return {
        "sensitivity": sensitivity(chart).tolist(),
        "log_exposure": axis.tolist(),
        "density_curves": curves.tolist(),
        "base": base.tolist(),
        "dyes": dyes.tolist(),
        "support": VISIBLE.tolist(),
    }
