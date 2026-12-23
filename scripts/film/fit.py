"""Fit scanner and positive-input colour paper coefficients.

Negative development adapts Andrea Volpato's spektrafilm (GPLv3,
https://github.com/andreavolpato/spektrafilm). See assets/spektrafilm/
for the code license, CC BY-SA 4.0 data terms and modifications.
"""

import math

import numpy as np
from numpy.linalg import inv

WAVELENGTH = np.arange(380, 781, 5)
REFERENCE_SLOPE = 0.60
WHITE_SLOPE = 0.50
# Independent mixture seeds, not positions in the evolving material catalogue.
# Retain the Frontier fit's summation order; rounding affects its optimizer.
STOCK_SEEDS = {
    "kodak_gold_200": 43326,
    "kodak_portra_800": 43329,
    "kodak_portra_160": 43327,
    "kodak_ektar_100": 43324,
    "kodak_portra_400": 43328,
    "fujifilm_c200": 43321,
    "fujifilm_pro_400h": 43322,
    "fujifilm_xtra_400": 43323,
    "kodak_ultramax_400": 43332,
}
# 2724 K, 4070 K, pooled 4000–6000 K, then 6500, 9000 and 11000 K.
FAMILIES = [slice(0, 1), slice(1, 2), slice(2, 20), slice(20, 26), slice(26, 32), slice(32, 38)]


def rows(matrix):
    return matrix / matrix.sum(-1, keepdims=True)


def normalize(density, target):
    """Scale each density triple to the requested geometric mean."""
    return target * density / np.prod(density, axis=-1, keepdims=True) ** (1 / 3)


class Observation:
    """Base-relative flux weights (..., wavelength, channel) and density per unit dye."""

    def __init__(self, weights, dyes):
        flux = weights.sum(-2, keepdims=True)
        if np.any(flux <= 0):
            raise ValueError("each channel needs positive flux through the film base")
        self.weights = weights / flux
        self.dyes = dyes

    def density(self, d):
        return -np.log10(10 ** (-d @ self.dyes.T) @ self.weights)

    def jacobian(self, d):
        through = self.weights * 10 ** (-d @ self.dyes.T)[:, None]
        return (through.swapaxes(-1, -2) @ self.dyes) / through.sum(-2)[..., None]

    def reference_jacobian(self, d):
        # Normalizing before the matrix product matches the scalar APD reference;
        # rounding here affects the second differences used for white-light curvature.
        through = (10 ** (-d @ self.dyes.T))[:, None] * self.weights
        return (through / through.sum(0)).T @ self.dyes


def develop(stock, exposure):
    def lookup(h, field):
        channels = np.array(stock[field]).T
        return np.stack([np.interp(x, stock["log_exposure"], y) for x, y in zip(h.T, channels)], -1)

    # DIR matrix rows are donors, columns are receivers.
    gamma = np.array(stock["gamma"])
    layer = lookup(exposure * gamma, "density_curves")
    coupled = exposure - layer @ np.array(stock["DIR_matrix"])
    return lookup(coupled * gamma, "pre_DIR_curves")


class Film:
    """Stock optics and developed neutral references."""

    def __init__(self, stock, grey_light):
        self.dyes = np.array(stock["dyes"])
        self.mask = np.array(stock["base"])
        self.support = np.array(stock["support"], bool)
        self.base = 10 ** (-self.mask) * self.support

        # The printing and camera fits use a two-stop increment in log exposure.
        h = np.array([math.log10(value + 1e-10) for value in grey_light])
        self.grey, self.bright = develop(stock, h + np.array([[0.0], [2.0]]) * np.log10(2))
        # For the stock receiver, meter the same neutral inputs as the renderer:
        # scale the light before applying the log-exposure floor.
        light = grey_light * np.array([[0.25], [4.0]])
        self.midscale = develop(stock, np.log10(light + 1e-10))

    def printing(self, apd, dyes):
        def extend(x):
            return np.interp(apd[:, 0], WAVELENGTH[self.support], x[self.support])

        mask = extend(self.mask)
        samples = np.stack([extend(channel) for channel in dyes.T], 1)
        return Observation(apd[:, 1:] * 10 ** (-mask[:, None]), samples)

    def observe(self, sensors, dyes):
        return Observation(sensors * self.base[:, None], dyes)


def curvature(reference, camera, film, forward):
    # Central second differences in normalized printing density, projected to the
    # chromatic plane. The two unused mixed neutral terms are not fitted.
    gain = REFERENCE_SLOPE / normalize(reference.density(film.bright), REFERENCE_SLOPE)
    tangent = reference.reference_jacobian(film.grey) * gain[:, None]
    steps = np.array([[1.0, 0, 0], [0, 0, 1], [1, 0, 1], [1, 1, 1], [2, 1, 1], [1, 1, 2]])
    step = 0.0005
    delta = step * steps @ inv(tangent).T
    samples = np.vstack([film.grey + delta, film.grey - delta, film.grey])
    residual = (
        reference.density(samples) - camera.density(samples) @ inv(forward).swapaxes(-1, -2)
    ) * gain
    bend = ((residual[..., :6, :] + residual[..., 6:12, :]) * 0.5 - residual[..., 12:, :]) / step**2
    red, blue, both, neutral, rn, bn = np.moveaxis(bend, -2, 0)
    rn = rn - red - neutral
    bn = bn - blue - neutral
    return np.stack(
        [
            red - rn / 3 + neutral / 9,
            both - red - blue - (rn + bn) / 3 + 2 * neutral / 9,
            blue - bn / 3 + neutral / 9,
        ],
        -2,
    )


def white_block(reference, camera, film, seed):
    random = np.random.default_rng(seed)
    mixtures = (random.uniform(0, 1.5, (384, 1)) + random.normal(0, 0.27, (384, 3))).clip(0, 1.85)
    r, g, b = reference.density(mixtures).T
    features = np.stack([r, g, b, r * r, g * g, b * b, r * g, g * b, b * r], -1)
    fit = np.linalg.pinv(features) @ camera.density(mixtures)
    forward = camera.jacobian(film.grey) @ inv(reference.reference_jacobian(film.grey))
    bend = curvature(reference, camera, film, forward)
    return np.concatenate([forward, fit, bend], -2)


def local_inverse(polynomial, relative):
    """Linearize the pooled white-light fit at the camera's calibrated neutral."""
    linear = polynomial[:3].T
    squares = polynomial[3:6].T
    rg, gb, br = polynomial[6:]

    def tangent(point):
        r, g, b = point
        cross = np.column_stack((rg * g + br * b, rg * r + gb * b, gb * g + br * r))
        return linear + squares * (2 * point) + cross

    center = np.full(3, 0.8)
    target = center * relative
    initial = inv(tangent(center))
    inverse = initial
    point = center
    for _ in range(2):
        # For a quadratic without a constant, J(x/2) x is the fitted response at x.
        point = point + initial @ (target - tangent(point / 2) @ point)
        inverse = inverse + initial @ (np.eye(3) - tangent(point) @ inverse)
    return inverse


def calibrated_forward(jacobian, neutral, polynomial=None):
    """Map a 0.60 reference ramp to the unnormalized sensor medians before ridge."""
    inverse = inv(jacobian)
    projected = inverse @ neutral
    if np.min(neutral) <= 0 or np.min(projected) <= 0:
        raise ValueError("scanner neutral must have positive sensor and reference slopes")
    if polynomial is None:
        return jacobian * (projected / REFERENCE_SLOPE)

    # The calibrated Jacobian supplies the mean density. Only the residual
    # after subtracting that much neutral uses the broadband tangent.
    scale = (REFERENCE_SLOPE / projected)[:, None]
    axis = (scale * inverse).mean(0)
    residual = np.eye(3) - np.outer(neutral / REFERENCE_SLOPE, axis)
    local = local_inverse(polynomial, normalize(neutral, WHITE_SLOPE) / REFERENCE_SLOPE)
    return inv(axis + (scale * local) @ residual)


def ridge(features, targets):
    x = features - features.mean(0)
    q = x.T @ x
    y = targets - targets.mean(0)
    # The centred intercept is unpenalized; normalized matrix rows leave six degrees of freedom.
    step = np.linalg.solve(q + np.eye(9) * np.trace(q) * 0.1 / 6, x.T @ y)
    return np.vstack([targets.mean(0) - features.mean(0) @ step, step])


def scanner(films, apd, camera, css, white, bands, delta):
    """Fit the ten intercept/feature rows consumed by interpretation/scanner.rs."""
    white_models, rgb_models = [], []
    lights_by_family = [(white[group, :, None], WHITE_SLOPE) for group in FAMILIES]
    lights_by_family.append((bands, REFERENCE_SLOPE))
    neutral = [[] for _ in lights_by_family]
    # The scanner training set is accumulated in stock ID order.
    for name, film in sorted(films.items()):
        dyes = film.dyes + delta
        reference = film.printing(apd, dyes)
        blocks = []
        # Bound the intermediate spectra and mixture arrays.
        for light in np.array_split(white, 5):
            sensor = css[:, None] * light[None, :, :, None]
            camera_view = film.observe(sensor, dyes)
            blocks.append(white_block(reference, camera_view, film, STOCK_SEEDS[name]))
        full = np.concatenate(blocks, 1)
        white_models.append(np.stack([full[:, group].mean(1) for group in FAMILIES], 1))
        rgb_models.append(
            np.stack(
                [
                    film.observe(band * css, dyes).jacobian(film.grey)
                    @ inv(reference.reference_jacobian(film.grey))
                    for band in bands
                ],
                1,
            )
        )

        # The neutral prior uses the catalogue dyes, not the empirical correction.
        for j, (lights, target) in enumerate(lights_by_family):
            for light in lights:
                obs = film.observe(css * light, film.dyes)
                neutral[j].append(normalize(obs.density(film.bright[None])[:, 0], target))

    white_fit = np.mean(white_models, 0)
    rgb_fit = np.mean(rgb_models, 0).mean(1)
    prior = np.stack([np.median(group, axis=0) for group in neutral], 1)

    # One row-major forward matrix and bend per white family, then RGB forward only.
    targets = []
    for blocks, rgb, ramps in zip(white_fit, rgb_fit, prior, strict=True):
        matrices = []
        for block, ramp in zip(blocks, ramps[:-1], strict=True):
            jacobian, polynomial, bend = np.split(block, (3, 12))
            matrices.append(calibrated_forward(jacobian, ramp, polynomial))
            matrices.append(bend.T)
        matrices.append(calibrated_forward(rgb, ramps[-1]))
        targets.append(np.ravel(matrices))

    features = rows(inv(camera)).reshape(len(camera), 9)
    return ridge(features, np.stack(targets)).astype("<f8")


def adjusted_pair(exposure, density, basis):
    """Remove negative film-record components while preserving density × exposure."""
    white = exposure.sum(1, keepdims=True)
    basis = rows(basis)
    corrected = white * rows((rows(exposure) @ basis).clip(0)) @ inv(basis)
    return corrected, density @ exposure @ inv(corrected)


def paper(films, apd, catalogue, exposure, density, basis):
    pairs = {(p["negative"], p["paper"]): p for p in catalogue["pairs"]}
    records, adjusted_density = adjusted_pair(exposure, density, basis)
    output = {}
    for medium in catalogue["paper"]:
        maps = []
        for name, film in films.items():
            pair = pairs[name, medium["id"]]
            weights = np.array(pair["weights"]) * film.base[:, None]
            transmitted = (10 ** (-film.grey @ film.dyes.T))[:, None] * weights
            # The flash reaches the paper without passing through the negative.
            flux = transmitted.sum(0) + pair["preflash"]
            jacobian = (transmitted.T @ film.dyes) / flux[:, None]
            printing = film.printing(apd, film.dyes)
            gain = normalize(printing.density(film.bright), 1)
            maps.append(jacobian @ inv(printing.reference_jacobian(film.grey)) @ np.diag(gain))
        output[medium["id"]] = rows(np.mean(maps, axis=0)) @ adjusted_density
    return records, output
