"""Spectral print readout in the fixed authoring reference.

Scanning and CAM16-UCS gamut compression adapted from Andrea Volpato's
spektrafilm (GPLv3). See assets/spektrafilm for sources and notices.
"""

import zlib

import colour
import numpy as np
import PyOpenColorIO as ocio
from scipy.interpolate import RegularGridInterpolator
from scipy.optimize import least_squares

from .materials import ROOT, read


def _transform(parameters, *, inverse=False):
    transform = ocio.GroupTransform(
        [
            ocio.BuiltinTransform(style="ACEScg_to_ACES2065-1"),
            ocio.FixedFunctionTransform(ocio.FIXED_FUNCTION_ACES_OUTPUT_TRANSFORM_20, parameters),
        ]
    )
    if inverse:
        transform.setDirection(ocio.TRANSFORM_DIR_INVERSE)
    cpu = ocio.Config.CreateRaw().getProcessor(transform).getDefaultCPUProcessor()

    def apply(rgb):
        result = np.array(rgb, dtype=np.float32, order="C", copy=True)
        cpu.applyRGB(result.reshape(-1, 3))
        return result.astype(float)

    return apply


def _view(response, white):
    """Integrate observed light at 380:5:780 nm and adapt it to the authoring white."""
    shape = colour.SpectralShape(380, 780, 5)
    observer = colour.MSDS_CMFS["CIE 1931 2 Degree Standard Observer"].copy().align(shape).values
    name = response["viewing_illuminant"]
    if name == "K75P":
        lamp = colour.SDS_LIGHT_SOURCES["Kinoton 75P"]
    elif name in colour.SDS_ILLUMINANTS:
        lamp = colour.SDS_ILLUMINANTS[name]
    else:
        raise ValueError(f"unknown print viewing illuminant: {name}")
    light = lamp.copy().align(shape).values
    weights = observer * light[:, None] / (light @ observer[:, 1])
    adapt = colour.adaptation.matrix_chromatic_adaptation_VonKries(
        weights.sum(axis=0), white, transform="CAT02"
    )

    base = np.asarray(response["base"], dtype=float)
    dyes = np.asarray(response["dyes"], dtype=float)
    if base.shape != light.shape or dyes.shape != observer.shape:
        raise ValueError("expected base and CMY spectra at 380:5:780 nm")

    # Unmeasured bands contribute no transmitted light but still count in
    # the complete viewing illuminant, unlike a densitometer's net reading.
    support = np.isfinite(dyes).all(axis=1) & np.isfinite(base)
    if not support.any() or np.isinf(base).any() or np.isinf(dyes).any():
        raise ValueError("invalid paper density spectra")
    base, dyes, weights = base[support], dyes[support], weights[support]

    def integrate(cmy):
        density = base + cmy @ dyes.T
        xyz = 10**-density @ weights
        # Preserve the log-domain scanner's black offset.
        return (xyz + 1e-10) @ adapt.T

    return integrate


def time_medium(response, grey, scale):
    """Keep the original neutral dye amounts when adjusting the print dye gains."""
    axis = np.asarray(response["log_exposure"])
    curves = np.asarray(response["density_curves"])
    if not np.all(np.diff(curves, axis=0) >= 0):
        raise ValueError("print calibration requires monotone dye amounts")

    timing = []
    for h, curve, gain in zip(grey, curves.T, scale, strict=True):
        if gain == 1:
            timing.append(0.0)
            continue
        target = np.interp(h, axis, curve)
        if not curve[0] * gain < target < curve[-1] * gain:
            raise ValueError("print grey outside the fitted response")
        timing.append(float(np.interp(target, curve * gain, axis) - h))
    return timing


class AuthoringReference:
    """Share the OCIO transforms and CAM16-UCS gamut boundary across print media."""

    def __init__(self, path=ROOT / "assets/ocio/authoring-reference.json"):
        config = read(path)
        if config["ocio_version"] != ocio.__version__:
            raise ValueError(f"{path}: expected OpenColorIO {config['ocio_version']}")
        self.parameters = config["reference"]["parameters"]
        self.forward = _transform(self.parameters)
        self.inverse = _transform(self.parameters, inverse=True)
        self.grey = self.forward([[0.18] * 3])[0]

        white = np.array(self.parameters[7:9])
        primaries = np.reshape(self.parameters[1:7], (3, 2))
        self.to_rgb = np.linalg.inv(colour.normalised_primary_matrix(primaries, white))
        self.viewing = dict(XYZ_w=colour.xy_to_XYZ(white), L_A=64.0, Y_b=20.0)
        self.boundary = self._chroma_boundary()

    def _rgb(self, j, c, h):
        jab = np.stack((j, c * np.cos(h), c * np.sin(h)), axis=-1)
        xyz = colour.CAM16UCS_to_XYZ(jab, **self.viewing)
        return xyz @ self.to_rgb.T

    def _chroma_boundary(self):
        """Bisect in chroma at fixed lightness and hue, closing the hue seam."""
        lightness = np.linspace(1.0, 110.0, 64)
        hue = np.linspace(-np.pi, np.pi, 721)
        j, h = np.meshgrid(lightness, hue[:-1], indexing="ij")
        low = np.zeros_like(j)
        high = np.full_like(j, 150.0)
        for _ in range(18):
            mid = (low + high) / 2
            rgb = self._rgb(j, mid, h)
            inside = np.all((rgb >= -1e-6) & (rgb <= 1 + 1e-6), axis=-1)
            low = np.where(inside, mid, low)
            high = np.where(inside, high, mid)
        return RegularGridInterpolator((lightness, hue), np.column_stack((low, low[:, 0])))

    def _finish(self, xyz):
        # Apply the sixth-power knee only to chroma; preserve J' and hue.
        j, a, b = colour.XYZ_to_CAM16UCS(xyz, **self.viewing).T
        h = np.arctan2(b, a)
        axis = self.boundary.grid[0]
        limit = np.maximum(1e-9, self.boundary((np.clip(j, axis[0], axis[-1]), h)))
        ratio = np.hypot(a, b) / limit
        c = limit * ratio / (1 + ratio**6) ** (1 / 6)
        return self._rgb(j, c, h)

    def grey_log_h(self, response):
        """Find the unadjusted print exposures reproducing 18% AP1 grey."""
        view = _view(response, self.viewing["XYZ_w"])
        axis = np.asarray(response["log_exposure"])
        curves = np.asarray(response["density_curves"]).T

        def residual(h):
            cmy = [np.interp(x, axis, c) for x, c in zip(h, curves, strict=True)]
            return self._finish(view(np.array([cmy])))[0] - self.grey

        initial = [np.interp(1, c, axis) for c in curves]
        fit = least_squares(
            residual, initial, bounds=(axis[0], axis[-1]), xtol=1e-13, ftol=1e-13, gtol=1e-13
        )
        if not fit.success or np.max(np.abs(fit.fun)) >= 1e-9:
            raise ValueError("paper cannot reach neutral authoring grey")
        return fit.x.tolist()

    def table(self, response, scanner_min, scanner_max, size):
        """Sample the CMY grid, yellow varying fastest, into compressed ACEScct triplets."""
        view = _view(response, self.viewing["XYZ_w"])
        axes = np.linspace(scanner_min, scanner_max, size).T
        grid = np.stack(np.meshgrid(*axes, indexing="ij"), axis=-1)
        # Expand only one cyan plane at a time into 81 spectral bands.
        rgb = np.concatenate([self._finish(view(plane.reshape(-1, 3))) for plane in grid])
        if not np.all((0 <= rgb) & (rgb <= 1)):
            raise ValueError("print readout outside the authoring gamut")

        carrier = self.inverse(rgb)
        if not np.all((0 <= carrier) & (carrier <= 1024)):
            raise ValueError("print readout outside the AP1 carrier range")
        if not np.all(np.abs(self.forward(carrier) - rgb) < 5e-5):
            raise ValueError("inaccurate authoring reference roundtrip")
        # Colour evaluates the log branch even at zero, where ACEScct is linear.
        with np.errstate(divide="ignore"):
            encoded = colour.models.log_encoding_ACEScct(carrier)
        return zlib.compress(encoded.astype("<f4").tobytes(), 9)
