"""Calibrate both Frontier adapters with one effective scanner observation."""

import numpy as np
from numpy.linalg import inv
from scipy.optimize import brentq, least_squares
from scipy.special import expit

from .fit import WAVELENGTH, Observation, mixtures, printing_observer, rows


def solve_dyes(observer, target):
    """Invert the modelled RGB observation by Newton steps in dye amounts."""
    d = target @ inv(observer.dyes.T @ observer.weights)
    for _ in range(6):
        d += np.linalg.solve(observer.jacobian(d), target - observer.density(d))
    if not np.allclose(observer.density(d), target, atol=1e-10, rtol=0):
        raise ValueError("RGB observation did not converge to the requested density")
    return d


def bands(peaks, widths):
    # Gaussian peak positions and FWHMs (nm), tapered at the spectral limits.
    core = np.exp(-4 * np.log(2) * ((WAVELENGTH[:, None] - peaks) / widths) ** 2)
    envelope = expit((WAVELENGTH - 400) / 7) * expit((711 - WAVELENGTH) / 8)
    return core * envelope[:, None]


def fit_bands(films, rgb_sensor, delta, correction, target):
    through, dyes, inverse = [], [], []
    for film in films.values():
        rgb = film.observe(rgb_sensor, film.dyes + delta)
        for level in (0.35, 0.65, 0.95):
            d = solve_dyes(rgb, np.full(3, level))
            through.append(10 ** (-film.mask - d @ rgb.dyes.T) * film.support)
            dyes.append(rgb.dyes)
            inverse.append(inv(rgb.reference_jacobian(d)))
    transmission = np.array(through)[:, None, :]
    start = np.array([630.0, 540.0, 455.0, 65.0, 65.0, 65.0])

    def residual(parameters):
        weights = rows(transmission * bands(parameters[:3], parameters[3:]).T)
        predicted = rows(correction @ (weights @ dyes @ inverse))
        # The paired frames identify one shared response, not a target for each stock.
        error = (predicted - target).mean(0)
        return np.r_[error.ravel() / 0.013, (parameters - start) / [24, 22, 22, 12, 12, 12]]

    fit = least_squares(
        residual,
        start,
        bounds=([595, 500, 425, 30, 30, 30], [685, 575, 490, 105, 105, 105]),
        max_nfev=250,
    )
    if not fit.success:
        raise ValueError(fit.message)
    return bands(fit.x[:3], fit.x[3:])


def broaden_red(sensor):
    """Use the wider red passband selected on paired negatives at matched contrast."""
    centroid = WAVELENGTH @ sensor[:, 0] / sensor[:, 0].sum()

    def red(peak):
        return bands(peak, 84.24386352588303)[:, 0]

    # The long-wave taper shifts the effective centre as the width changes.
    peak = brentq(lambda p: (WAVELENGTH - centroid) @ red(p), 590, 700)
    result = sensor.copy()
    result[:, 0] = red(peak)
    return result


def stock_scale(films, sensor, correction, reference_span):
    """Match the ensemble span in native codes, retaining differences between stocks."""
    spans = []
    for film in films.values():
        low, high = film.observe(sensor, film.dyes).density(film.midscale)
        # A stock's zero-exposure density cancels in the difference.
        span = correction @ (high - low)
        if not np.all(np.isfinite(span) & (span > 0)):
            raise ValueError("invalid Frontier midtone span")
        spans.append(span)
    return reference_span / np.mean(spans)


def chromatic_fit(meter, scanner, correction, density, grey, gain):
    """Fit the scanner's departure from the balanced neutral at each density."""
    # Express the corrected observation in units of balanced density at grey.
    at_grey = meter.amounts(grey)
    direction = np.linalg.solve(meter.jacobian(at_grey), gain)
    slope = correction @ scanner.jacobian(at_grey) @ direction
    if not (np.isfinite(slope) & (slope > 0)).all():
        raise ValueError("invalid Frontier response to neutral density")

    def observe(apd):
        return scanner.density(meter.amounts(apd)) @ correction.T

    offset = (density - grey) / gain
    neutral = offset.mean(axis=1, keepdims=True)
    change = observe(density) - observe(grey + neutral * gain)
    residual = change / slope - (offset - neutral)

    # A full quadratic except for the three pure neutral terms (1, G, G²).
    r, g, b = offset.T
    u, v = r - g, b - g
    design = np.column_stack((u, v, u * u, u * v, v * v, u * g, v * g))
    terms, _, rank, _ = np.linalg.lstsq(design, residual, rcond=None)
    if rank != design.shape[1] or not np.isfinite(terms).all():
        raise ValueError("underdetermined Frontier characterization")
    return terms


def receiver(donors, apd, sensor, correction, anchors):
    """Give each optical donor equal weight, independent of the named-stock fit."""
    fits = []
    for name, base, dyes, support in donors:
        meter = printing_observer(apd, base, dyes, support)
        scanner = Observation(sensor * (10**-base * support)[:, None], dyes)
        fits.append(chromatic_fit(meter, scanner, correction, mixtures(name), *anchors[name]))
    return np.mean(fits, axis=0)
