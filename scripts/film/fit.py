"""Fit scanner and Frontier coefficients.

Negative development adapts Andrea Volpato's spektrafilm (GPLv3,
https://github.com/andreavolpato/spektrafilm). See assets/spektrafilm/
for the code license, CC BY-SA 4.0 data terms and modifications.
"""

import numpy as np
from numpy.linalg import inv

WAVELENGTH = np.arange(380, 781, 5)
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

    def amounts(self, target):
        """Recover signed mixture coordinates from one three-channel printing meter."""
        jacobian = self.weights.T @ self.dyes
        steps = target @ np.linalg.inv(jacobian).T
        for _ in range(10):
            transmission = 10 ** (-steps @ self.dyes.T)
            flux = transmission @ self.weights
            error = -np.log10(flux) - target
            if np.max(np.abs(error)) < 1e-12:
                return steps
            derivative = np.stack(
                [(transmission @ (self.weights * band[:, None])) / flux for band in self.dyes.T],
                axis=-1,
            )
            steps -= np.linalg.solve(derivative, error[..., None])[..., 0]
        raise ValueError("printing density inversion did not converge")

    def reference_jacobian(self, d):
        # Retain the scalar Frontier reference’s normalization order.
        through = (10 ** (-d @ self.dyes.T))[:, None] * self.weights
        return (through / through.sum(0)).T @ self.dyes


def printing_observer(apd, base, dyes, support):
    """Extend supported endpoints for APD integration only."""

    def extend(x):
        return np.interp(apd[:, 0], WAVELENGTH[support], x[support])

    samples = np.stack([extend(channel) for channel in dyes.T], axis=1)
    return Observation(apd[:, 1:] * 10 ** -extend(base)[:, None], samples)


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

        # For the stock receiver, meter the same neutral inputs as the renderer:
        # scale the light before applying the log-exposure floor.
        light = grey_light * np.array([[0.25], [4.0]])
        self.midscale = develop(stock, np.log10(light + 1e-10))

    def observe(self, sensors, dyes):
        return Observation(sensors * self.base[:, None], dyes)


def ridge(features, targets):
    x = features - features.mean(0)
    q = x.T @ x
    y = targets - targets.mean(0)
    # The centred intercept is unpenalized; normalized matrix rows leave six degrees of freedom.
    step = np.linalg.solve(q + np.eye(9) * np.trace(q) * 0.1 / 6, x.T @ y)
    return np.vstack([targets.mean(0) - features.mean(0) @ step, step])


def mixtures(name):
    """Use the same net APD samples for every dye alternative and sensor."""
    random = np.random.default_rng(STOCK_SEEDS[name])
    return (random.uniform(0, 1.5, (384, 1)) + random.normal(0, 0.27, (384, 3))).clip(0, 1.85)


def scanner(donors, apd, camera, css, white, bands):
    """White-light families and separated RGB, one band per sensor channel."""
    families = [css[:, None] * white[group, :, None] for group in FAMILIES]
    targets = scanner_targets(donors, apd, [*families, css[:, None] * bands])
    return camera_fit(camera, targets)


def rgb_sensors(css, bands):
    """Spectral weights for simultaneous illumination and ordered channel sums."""
    primary = (css[:, None] * bands).sum(axis=2)
    if np.any(primary <= 0):
        raise ValueError("each LED needs positive response on its primary channel")
    # All photosites see the same sum of emitters, before film base and log.
    light = (bands / primary[:, :, None, :]).sum(axis=-1, keepdims=True)
    simultaneous = css[:, None] * light
    # In each separate exposure one LED illuminates every photosite. Its
    # intensity cancels against that exposure's own clear-film measurement.
    summed = css.sum(axis=-1, keepdims=True)[:, None] * bands
    return simultaneous, summed


def rgb_scanners(donors, apd, camera, css, bands):
    targets = scanner_targets(donors, apd, rgb_sensors(css, bands))
    # A triple can combine different cameras. Pool across them rather than
    # treating the viewing transform as a physical camera measurement.
    return camera_fit(camera, targets[:, 0]), targets[:, 1].mean(0).astype("<f8")


def scanner_targets(donors, apd, families):
    """Fit camera density as a quadratic in net printing density, without a neutral prior."""
    models = []
    for name, base, dyes, support in donors:
        reference = printing_observer(apd, base, dyes, support)
        density = mixtures(name)
        amounts = reference.amounts(density)
        r, g, b = density.T
        design = np.stack([r, g, b, r * r, g * g, b * b, r * g, g * b, b * r], axis=1)
        inverse = np.linalg.pinv(design)
        transmission = 10**-base * support

        def observe(sensors):
            observer = Observation(sensors * transmission[:, None], dyes)
            return (inverse @ observer.density(amounts)).mean(1)

        models.append(np.stack([observe(group) for group in families], axis=1))

    return np.mean(models, axis=0)


def camera_fit(camera, targets):
    features = rows(inv(camera)).reshape(len(camera), 9)
    return ridge(features, targets.reshape(len(camera), -1)).astype("<f8")
