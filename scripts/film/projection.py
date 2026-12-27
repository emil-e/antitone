"""Compile named-negative exposures from a shared incident-light reconstruction."""

from hashlib import sha256
import io
import lzma

import colour
import numpy as np

from .reconstruction import reconstruct
from .spectra import sample_table

PRIOR = "illumination/athanor2027_reflectance_xy_tc.npy.xz"
SHAPE = colour.SpectralShape(380, 780, 5)
OBSERVER = colour.MSDS_CMFS["CIE 1931 2 Degree Standard Observer"]


def standards():
    """Use published samples, without an interpolation pass over the observer."""
    basis = colour.colorimetry.SDS_BASIS_FUNCTIONS_CIE_ILLUMINANT_D_SERIES
    spectra = [
        OBSERVER,
        colour.SDS_ILLUMINANTS["D55"],
        colour.SDS_ILLUMINANTS["D65"],
        colour.SDS_LIGHT_SOURCES["Incandescent"],
        basis["S0"],
        basis["S1"],
        basis["S2"],
    ]
    nm = SHAPE.wavelengths
    return np.column_stack([nm, *(s.values[np.isin(s.wavelengths, nm)] for s in spectra)])


def ap1_to_xyz(reference):
    # Match the Spektrafilm input transform down to float64 rounding: integrate
    # the mean-normalized light against each aligned observer channel separately.
    observer = OBSERVER.copy().align(SHAPE).values
    light = reference / reference.mean()
    xyz = np.array([np.sum(light * channel) for channel in observer.T])
    return colour.RGB_to_XYZ(
        np.eye(3), "ACEScg", illuminant=xyz[:2] / xyz.sum(), chromatic_adaptation_transform="CAT16"
    ).T


def project(stocks, provenance, prior_bytes):
    """Yield the stock ID, AP1-to-XYZ rows and little-endian float32 exposure grid."""
    data = lzma.decompress(prior_bytes)
    if sha256(data).hexdigest() != provenance["reflectance_sha256"]:
        raise ValueError("expected the pinned Athanor 2027 reflectance table")
    prior = np.load(io.BytesIO(data), allow_pickle=False).astype(float)
    inputs = standards()
    if sha256(inputs.astype("<f8").tobytes()).hexdigest() != provenance["standards_sha256"]:
        raise ValueError("unexpected observer, illuminants or daylight basis")
    size = provenance["spectra_size"]
    if prior.shape != (size, size, provenance["wavelengths"]):
        raise ValueError("expected a common chromaticity grid and spectral shape")

    references = {"D55": inputs[:, 4], "T": inputs[:, 6]}
    lights = {}
    for name, stock in stocks.items():
        sensitivity = np.asarray(stock["response"]["sensitivity"], dtype=float)
        if (
            sensitivity.shape != (len(inputs), 3)
            or not np.isfinite(sensitivity).all()
            or (sensitivity < 0).any()
            or not (sensitivity > 0).any(axis=0).all()
        ):
            raise ValueError(f"{name}: expected nonnegative spectral sensitivity in each layer")

        calibration = stock["calibration"]
        grey = np.asarray(calibration["grey"], dtype=float)
        if grey.shape != (3,) or not (np.isfinite(grey).all() and (grey > 0).all()):
            raise ValueError(f"{name}: expected three positive grey exposures")
        illuminant = calibration["illuminant"]
        if illuminant not in references:
            raise ValueError(f"{name}: unsupported illuminant {illuminant}")

        if illuminant not in lights:
            lights[illuminant] = (
                ap1_to_xyz(references[illuminant]),
                reconstruct(inputs, prior, illuminant),
            )
        matrix, light = lights[illuminant]

        # Place 18% grey after the same chromaticity interpolation as the baker.
        table = light @ sensitivity
        reference = sample_table(matrix @ np.full(3, 0.18), table)
        encoded = (table * (grey / reference)).astype("<f4")
        if not (np.isfinite(encoded).all() and (encoded > 0).all()):
            raise ValueError(f"{name}: invalid layer exposures")
        yield name, matrix.tolist(), encoded
