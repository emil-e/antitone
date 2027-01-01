"""Generate candidate broadband responses and screen for dye separation.

Use the historical nine-stock spektrafilm catalogue (Andrea Volpato) for the
screen and the unprofiled fit. See assets/spektrafilm for sources and notices.
"""

import colour
import numpy as np
from scipy.special import expit
from scipy.stats import qmc

from . import fit
from .calibrate import grey_exposure
from .fit import WAVELENGTH
from .materials import ROOT
from .projection import standards
from .scanner_inputs import white_lights
from .spectra import load_catalogue

CMF = standards()[:, 1:4]


def illuminant(name):
    lamp = colour.SDS_ILLUMINANTS[name]
    return lamp.values[np.isin(lamp.wavelengths, WAVELENGTH)]


def lamps(source):
    cool = white_lights(source, CMF)[[20, 22, 24]]
    cie = [illuminant(name) for name in ("D65", "LED-B5", "FL7", "FL10")]
    return np.vstack([*cie, cool, np.ones(len(WAVELENGTH))])


def catalogue():
    data, light, remaps = load_catalogue(ROOT / "assets/spektrafilm")
    stocks = {p["id"]: p for p in data["negative"]}
    result = {}
    for name in fit.STOCK_SEEDS:
        stock = stocks[name]
        grey = grey_exposure(stock, light, remaps[stock["illuminant"]])
        result[name] = stock, grey
    return result


def bell(u):
    center = [575, 500, 425] + u[:, :3] * [85, 75, 68]
    delta = WAVELENGTH[:, None] - center[:, None]
    width = 14 + 33 * np.where(delta < 0, u[:, None, 3:6], u[:, None, 6:9])
    return np.exp(-0.5 * (delta / width) ** 2)


def band(u):
    lo = [545, 440, 395] + u[:, :3] * [59, 72, 35]
    hi = [650, 550, 465] + u[:, 3:6] * [66, 68, 72]
    rise = (WAVELENGTH[:, None] - lo[:, None]) / (5 + 18 * u[:, None, 6:9])
    fall = (hi[:, None] - WAVELENGTH[:, None]) / (5 + 18 * u[:, None, 9:12])
    return expit(rise) * expit(fall)


def responses(shape, u, lights):
    window = expit((WAVELENGTH - 397) / 5) * expit((693 - WAVELENGTH) / 7)
    leakage = 0.045 * u[:, None, 12:15] ** 2
    lamp = lights[(u[:, 15] * len(lights)).astype(int)]
    sensors = (shape(u) + leakage) * window[:, None] * lamp[..., None]
    return sensors / sensors.sum(axis=1, keepdims=True)


def grey_optics(stock, grey):
    # The separation screen extends measured endpoints; density fitting
    # instead excludes unsupported scanner wavelengths via fit.Film.
    support = np.array(stock["support"], bool)

    def extend(x):
        return np.interp(WAVELENGTH, WAVELENGTH[support], np.asarray(x)[support])

    dyes = np.column_stack([extend(d) for d in np.asarray(stock["dyes"]).T])
    amounts = fit.develop(stock, np.log10(grey[None] + 1e-10))[0]
    return 10 ** (-extend(stock["base"]) - dyes @ amounts), dyes


def screen(sensors, films):
    centroids = np.einsum("nwc,w->nc", sensors, WAVELENGTH)
    keep = (np.diff(centroids, axis=1) < 0).all(axis=1)
    for transmission, dyes in films:
        flux = sensors * transmission[:, None]
        derivative = (flux / flux.sum(1, keepdims=True)).swapaxes(1, 2) @ dyes
        keep &= np.linalg.cond(derivative) < 4
    return sensors[keep]


def families(lights, stocks):
    films = [grey_optics(*stock) for stock in stocks.values()]
    for shape, seed in ((bell, 331), (band, 462)):
        points = qmc.Sobol(16, scramble=True, seed=seed).random_base2(14)
        yield np.concatenate(
            [screen(responses(shape, u, lights), films) for u in np.split(points, 32)]
        )
