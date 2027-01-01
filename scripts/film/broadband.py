"""Fit independent matrix, ICC and unprofiled broadband scanner models.

The matrix fit uses HR-1 from Athanor 2027, Paulo Cunha Martins – Alchemy
Color, CC BY-SA 4.0. See assets/scan and assets/spektrafilm for sources,
modifications and the Academy APD notice.
"""

import argparse
from hashlib import sha256
import json
from pathlib import Path
from zipfile import BadZipFile
import zlib

import colour
import numpy as np
from numpy.linalg import inv
import scipy

from . import broadband_inputs, fit, optics
from .benchmarks import athanor
from .broadband_inputs import CMF, illuminant
from .fit import WAVELENGTH, rows
from .inputs import APD_SHA256, read_apd
from .materials import ROOT, producer_hashes, read
from .scanner_inputs import AP1, BRADFORD

D50 = np.array([0.3457, 0.3585, 1 - 0.3457 - 0.3585]) / 0.3585
D50_OBSERVER = rows((CMF * illuminant("D50")[:, None]).T).T


def adapt(white):
    """XYZ to AP1, adapting the calibration white to AP1 white."""
    gain = (BRADFORD @ AP1.sum(1)) / (BRADFORD @ white)
    return inv(AP1) @ inv(BRADFORD) @ np.diag(gain) @ BRADFORD


def to_ap1(slopes):
    """Re-express normalized D50 slopes for comparisons with matrix fits."""
    return rows(slopes @ np.diag(1 / D50) @ inv(adapt(D50)))


def matrix_rows(sensors, patches, light):
    """Fit device to XYZ preserving white; return normalized AP1-to-device rows.

    Sensors include their own illumination and integrate to unity per channel.
    The light argument applies only to target colorimetry.
    """
    xyz = CMF * light[:, None]
    xyz /= xyz[:, 1].sum()
    white = xyz.sum(0)
    # White fixes the row sum of each XYZ output, leaving two free directions.
    contrast = np.array([[1, 0], [0, 1], [-1, -1]])
    x = sensors @ contrast
    weighted = x.swapaxes(1, 2) @ (patches.T @ patches)
    residual = xyz - sensors.mean(-1, keepdims=True) * white
    matrix = white / 3 + contrast @ np.linalg.solve(weighted @ x, weighted @ residual)
    return rows(inv(adapt(white) @ matrix.swapaxes(1, 2)))


def medium(code):
    """Extend supported print spectra to the profile simulation grid."""
    asset = read(ROOT / f"assets/materials/paper/kodak_{code}.json")
    response = asset["response"]
    base = np.asarray(response["base"], float)
    dyes = np.asarray(response["dyes"], float) * asset["calibration"]["dye_scale"]
    valid = np.isfinite(dyes).all(axis=1) & np.isfinite(base)

    def extend(x):
        return np.interp(WAVELENGTH, WAVELENGTH[valid], x[valid])

    return np.column_stack([extend(d) for d in dyes.T]), extend(base)


def local_rows(sensors, medium):
    """Mean normalized d(log device)/d(log XYZ) at three D50 neutrals."""
    dyes, base = medium
    through = 10 ** -base[:, None]
    cie = fit.Observation(through * D50_OBSERVER, dyes)
    device = fit.Observation(through * sensors, dyes)
    # Observation measures above base, but probe levels refer to clear light.
    base_density = -np.log10((through * D50_OBSERVER).sum(0))
    amounts = cie.amounts(-np.log10([[0.08], [0.18], [0.35]]) - base_density)
    if np.any(amounts < 0):
        raise ValueError("profile probes outside the positive dye gamut")
    return np.mean([rows(device.jacobian(d) @ inv(cie.jacobian(d))) for d in amounts], axis=0)


def global_rows(sensors, patches):
    """Inverse of a single unconstrained device-to-relative-XYZ profile."""
    xyz = patches @ D50_OBSERVER
    profiles = [np.linalg.pinv(patches @ s) @ xyz for s in batches(sensors, 256)]
    return rows(inv(np.concatenate(profiles)).swapaxes(1, 2))


def batches(values, size):
    for i in range(0, len(values), size):
        yield values[i : i + size]


def affine(observations, targets, prior, sigma):
    """Equal mass per calibration method, retaining the sensor-family prior."""
    count, n, _, _ = observations.shape
    x = observations.reshape(-1, 9)
    weights = np.tile(prior, count) / count
    center = weights @ x
    # Row sums are fixed; isotropic ridge in nine entries is equivalent to
    # ridge in the six orthonormal chromatic coordinates. Do not penalize bias.
    delta = x - center
    weighted = delta * weights[:, None]
    gram = weighted.T @ delta + np.eye(9) * sigma**2
    cross = weighted.reshape(count, n, 9).sum(0).T @ targets
    slope = np.linalg.solve(gram, cross)
    return np.vstack([prior @ targets - center @ slope, slope])


def optical_targets(sensors, donors, apd):
    """Pool the camera fit's forward polynomials over this sheet's donors."""
    blocks = [fit.scanner_targets(donors, apd, [s[:, None]])[:, 0] for s in batches(sensors, 512)]
    return np.concatenate(blocks).reshape(len(sensors), 27)


def moments(sensors, stock, grey, apd, rng):
    """Normal equations for within-system, within-stock density differences."""
    film = fit.Film(stock, grey)
    signal = rng.uniform(-4, 4, (384, 1)) + 0.5 * rng.normal(size=(384, 3))
    amounts = fit.develop(stock, np.log10(grey) + signal * np.log10(2))
    meter = fit.printing_observer(apd, film.mask, film.dyes, film.support)
    target = meter.density(amounts)
    xx = np.zeros((3, 3))
    xy = np.zeros((3, 3))
    for group in batches(sensors, 256):
        x = film.observe(group, film.dyes).density(amounts).clip(0, 38)
        x -= x.mean(1, keepdims=True)
        xx += (x.swapaxes(1, 2) @ x).sum(0)
        xy += x.sum(0).T @ target
    return xx, xy


def generic(xx, xy):
    # Store the inverse of the fitted map so the same forward-model runtime
    # applies it. Centering is a loss on differences, not an inference offset.
    result = np.zeros((9, 3))
    result[:3] = inv(np.linalg.solve(xx, xy))
    return result.ravel()


def train(families, stocks, donors, apd, chart, holdouts):
    sensors = np.concatenate(families)
    prior = np.concatenate([np.full(len(s), 0.5 / len(s)) for s in families])
    sample = np.random.default_rng(82)
    subset = np.concatenate([sample.choice(s, 2048, replace=False) for s in families])
    rng = np.random.default_rng(31187)

    positive = medium("2383")
    dyes, base = positive
    amounts = np.random.default_rng(433).uniform(0.05, 1.4, (320, 3))
    patches = 10 ** (-base - amounts @ dyes.T)
    matrix = np.stack([matrix_rows(sensors, p, illuminant("D65")) for p in (chart, patches)])
    icc = np.stack([local_rows(sensors, positive), global_rows(sensors, patches)])

    targets, equations = [], []
    for name in optics.STILLS:
        print("Fitting", name, flush=True)
        targets.append(optical_targets(sensors, [d for d in donors if d[0] == name], apd))
        equations.append(moments(subset, *stocks[name], apd, rng))

    folds = (None, *optics.STILLS) if holdouts else (None,)
    for omit in folds:
        keep = [i for i, n in enumerate(optics.STILLS) if n != omit]
        y = np.mean([targets[i] for i in keep], axis=0)
        yield (
            omit,
            {
                "matrix": affine(matrix, y, prior, 0.055),
                "icc": affine(icc, y, prior, 0.060),
                "generic": generic(*np.sum([equations[i] for i in keep], axis=0)),
            },
        )


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def provenance(args, families, files):
    scripts = [
        "broadband.py",
        "broadband_inputs.py",
        "calibrate.py",
        "fit.py",
        "inputs.py",
        "materials.py",
        "optics.py",
        "projection.py",
        "scanner_inputs.py",
        "spectra.py",
    ]
    inputs = [
        "materials/paper/kodak_2383.json",
        "spektrafilm/catalog.json.z",
        "spektrafilm/irradiance_xy_tc.f16.z",
        "spektrafilm/input_gamut_D55.f64.z",
        "spektrafilm/input_gamut_T.f64.z",
    ]
    return {
        "versions": {
            "colour-science": colour.__version__,
            "numpy": np.__version__,
            "scipy": scipy.__version__,
        },
        "coordinates": {
            "matrix": "row-normalized AP1 to device",
            "icc": "row-normalized log D50-relative XYZ to log device",
            "generic": "no features",
        },
        "systems": {
            name: {
                "count": len(sensors),
                "f64le_sha256": sha256(sensors.astype("<f8", copy=False)).hexdigest(),
            }
            for name, sensors in zip(("bell", "band"), families, strict=True)
        },
        "input_sha256": {
            "optics.npz": digest(args.optics),
            "apd_numeric": APD_SHA256,
            "IESTM30_15_Sspds.dat": digest(args.source / "IESTM30_15_Sspds.dat"),
            athanor.CHARTS["HR-1"][0]: athanor.CHARTS["HR-1"][1],
            **{name: digest(ROOT / "assets" / name) for name in inputs},
        },
        "producer_sha256": {
            **producer_hashes(*scripts),
            "benchmarks/athanor.py": digest(Path(athanor.__file__)),
        },
        "output_sha256": {name: sha256(value).hexdigest() for name, value in files.items()},
    }


def generate(args):
    apd = read_apd(args.apd)
    donors = list(optics.donors(args.optics))
    _, _, chart = athanor.chart(args.athanor, "HR-1")
    stocks = broadband_inputs.catalogue()
    lights = broadband_inputs.lamps(args.source)
    families = list(broadband_inputs.families(lights, stocks))
    files = {}
    for omit, models in train(families, stocks, donors, apd, chart, args.holdouts):
        for name, data in models.items():
            if not np.isfinite(data).all():
                raise ValueError(f"nonfinite broadband {name} fit")
            path = f"broadband-{name}.f64"
            files[f"{omit}/{path}" if omit else path] = data.astype("<f8").tobytes()
    installed = {k: v for k, v in files.items() if "/" not in k}
    record = provenance(args, families, installed)
    files["broadband-provenance.json"] = (json.dumps(record, indent=2) + "\n").encode()
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--apd", type=Path, required=True)
    parser.add_argument("--optics", type=Path, required=True)
    parser.add_argument(
        "--source", type=Path, required=True, help="directory with TM-30-15 source spectra"
    )
    parser.add_argument(
        "--athanor", type=Path, required=True, help="Athanor 2027 root with data/charts"
    )
    parser.add_argument("--output", type=Path, required=True, help="fresh candidate directory")
    parser.add_argument("--holdouts", action="store_true", help="also fit without each still sheet")
    args = parser.parse_args()
    if args.output.exists():
        parser.error("choose a fresh output directory")
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            files = generate(args)
        args.output.mkdir(parents=True)
        for name, data in files.items():
            path = args.output / name
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(data)
            print(name, sha256(data).hexdigest())
    except (
        ValueError,
        KeyError,
        OSError,
        FloatingPointError,
        BadZipFile,
        EOFError,
        zlib.error,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
