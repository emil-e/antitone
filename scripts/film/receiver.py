"""Calibrate both Frontier adapters with one effective scanner observation."""

import numpy as np
from numpy.linalg import inv
from scipy.optimize import brentq, least_squares
from scipy.special import expit

from .fit import WAVELENGTH, adjusted_pair, normalize, rows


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


def receiver(films, apd, sensor, correction, delta, exposure, density, basis):
    maps = []
    for film in films.values():
        reference = film.printing(apd, film.dyes + delta)
        scanner = film.observe(sensor, film.dyes + delta)
        gain = normalize(film.printing(apd, film.dyes).density(film.bright), 1)
        maps.append(
            correction
            @ scanner.reference_jacobian(film.grey)
            @ inv(reference.reference_jacobian(film.grey))
            @ np.diag(gain)
        )
    response = rows(np.mean(maps, axis=0))
    # Frontier anchors its own grey, so the input records here have unit white.
    _, adjusted_density = adjusted_pair(rows(exposure), rows(response @ density), basis)
    return adjusted_density
