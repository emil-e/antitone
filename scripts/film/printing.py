"""Balance a filtered enlarger for each developed negative and print medium.

The light and dichroic filter model adapts Andrea Volpato's spektrafilm
(GPLv3). See assets/spektrafilm for sources, licences and modifications.
"""

import numpy as np
from scipy.optimize import least_squares

from .spectra import sample_table

LIGHT_FLOOR = 1e-10


def neutral_density(film, table, level):
    """Expose an AP1 neutral through the actual float32 grid and develop with S4."""
    xyz = np.asarray(film["matrix"]) @ np.full(3, 0.18)
    h = np.log10(level * sample_table(xyz, table) + LIGHT_FLOOR)
    axis = film["log_exposure"]
    curves = np.asarray(film["density_curves"]).T
    if not (np.isfinite(curves) & (curves >= 0)).all():
        raise ValueError(f"{film['id']}: S4 needs finite nonnegative dye amounts")

    def amounts(x):
        return np.array([np.interp(u, axis, c) for u, c in zip(x, curves, strict=True)])

    slope = amounts([0.5] * 3) - amounts([-0.5] * 3)
    if not (slope > 0).all():
        raise ValueError(f"{film['id']}: S4 needs positive midscale slopes")

    # An achromatic input need not give equal layer exposures. Compare each
    # donor's actual development to its value at the receiver's exposure.
    actual = amounts(h)
    donors = np.array([[0, 0.30, 0], [0.30, 0, 0.25], [0.10, 0.30, 0]])
    corrected = h.copy()
    for i, receiver in enumerate(h):
        matched = amounts([receiver] * 3)
        load = 0.5 * np.maximum(actual - matched, 0) if i == 2 else 4 * actual
        share = np.divide(matched, matched + load, out=np.zeros(3), where=matched > 0)
        corrected[i] += ((matched - actual) * share / slope) @ donors[:, i]

    base = np.asarray(film["base"])
    dyes = np.asarray(film["dyes"])
    support = np.asarray(film["support"])
    if (
        base.shape != (81,)
        or dyes.shape != (81, 3)
        or support.shape != (81,)
        or support.dtype != bool
    ):
        raise ValueError(f"{film['id']}: expected base, CMY dyes and support at 380:5:780 nm")
    density = base + dyes @ amounts(corrected)
    if not np.isfinite(density).all() or (density[support] < 0).any():
        raise ValueError(f"{film['id']}: invalid optical density at grey")
    return density


def grey_transmission(film, table):
    density = neutral_density(film, table, 1)
    return np.power(10.0, -density, where=film["support"], out=np.zeros_like(density))


class Enlarger:
    """TH-KG3 lamp with three variable dichroic filters on a common light path."""

    def __init__(self, source):
        self.lamp = np.asarray(source["lamp"], dtype=float)
        self.filters = np.asarray(source["filters"], dtype=float)
        if self.lamp.shape != (81,) or not (np.isfinite(self.lamp) & (self.lamp >= 0)).all():
            raise ValueError("expected nonnegative enlarger light at 380:5:780 nm")
        if self.filters.shape != (81, 3) or not ((self.filters >= 0) & (self.filters <= 1)).all():
            raise ValueError("expected CMY filter transmittances in [0, 1] at 380:5:780 nm")

    def light(self, cc):
        # 100 CC removes one log unit where a fully inserted filter blocks all light.
        insertion = 1 - 10 ** (-cc / 100)
        return self.lamp * np.prod(1 - (1 - self.filters) * insertion, axis=1)

    def balance(self, transmission, sensitivity, target):
        """Match layer ratios with filtration, then set the common print exposure."""
        unfiltered = (transmission * self.lamp) @ sensitivity
        if not (np.isfinite(unfiltered) & (unfiltered > 0)).all():
            raise ValueError("no light reaches one or more print layers")

        # The native stage adds light both before and after timing. Remove
        # the latter from the target so time remains a common multiplier.
        required = 10.0**target - LIGHT_FLOOR
        if not (required > 0).all():
            raise ValueError("neutral grey is below the print exposure floor")
        aim = np.log10(required)

        def error(values, active):
            cc = np.zeros(3)
            cc[active] = values
            flux = (transmission * self.light(cc)) @ sensitivity
            difference = np.log10(flux + LIGHT_FLOOR) - aim
            return difference - difference.mean()

        # Leave one filter open. Allow the solver to cross a boundary so an
        # exact zero setting is attainable; accept only physical solutions.
        candidates = []
        for i in range(3):
            active = np.arange(3) != i
            fit = least_squares(error, [50, 50], args=(active,), bounds=(-1, 301), gtol=1e-13)
            settings = np.clip(fit.x, 0, 300)
            if fit.success and np.max(np.abs(error(settings, active))) < 1e-9:
                cc = np.zeros(3)
                cc[active] = settings
                candidates.append(cc)
        if not candidates:
            raise ValueError("cannot reach neutral grey with the available filters")

        cc = min(candidates, key=np.sum)
        weights = self.light(cc)[:, None] * sensitivity
        flux = transmission @ weights
        duration = 10 ** np.mean(aim - np.log10(flux + LIGHT_FLOOR))
        achieved = np.log10((flux + LIGHT_FLOOR) * duration + LIGHT_FLOOR)
        if not np.max(np.abs(achieved - target)) < 1e-8:
            raise ValueError("print exposure misses neutral grey")
        return cc.tolist(), weights.tolist(), float(duration)

    def calibrate(self, paper, response, transmissions):
        medium = paper["id"]
        sensitivity = np.asarray(response["sensitivity"], dtype=float)
        if (
            sensitivity.shape != (81, 3)
            or not np.isfinite(sensitivity).all()
            or (sensitivity < 0).any()
        ):
            raise ValueError(f"{medium}: expected linear print sensitivities at 380:5:780 nm")

        # The native developer applies any dye-gain timing offset after printing.
        target = np.asarray(paper["positive_gray_logH"])
        for stock, transmission in transmissions.items():
            try:
                cc, weights, duration = self.balance(transmission, sensitivity, target)
            except ValueError as error:
                raise ValueError(f"{stock} / {medium}: {error}") from error
            yield (
                cc,
                {
                    "negative": stock,
                    "paper": medium,
                    "weights": weights,
                    "print_exposure": duration,
                },
            )
