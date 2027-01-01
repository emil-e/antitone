"""Prepare the white/separated and simultaneous RGB training banks from local data."""

import argparse
import csv
from hashlib import sha256
from io import StringIO
from pathlib import Path
import re

import numpy as np

from .fit import WAVELENGTH, rows
from .inputs import read_apd
from .materials import ROOT, read

STUDY = ROOT / "studies/scanner-characterization"
# Matrix conventions in crates/capture/src/camera_basis.rs. The study pairs
# particular LibRaw rows with measured sensitivities, not decoder defaults.
AP1 = np.array(
    [
        [0.6624541811085053, 0.13400420645643313, 0.1561876870049078],
        [0.27222871678091454, 0.6740817658111483, 0.05368951740793705],
        [-0.005574649490394108, 0.004060733528982826, 1.0103391003129971],
    ]
)
SRGB = np.array(
    [
        [0.4124564, 0.3575761, 0.1804375],
        [0.2126729, 0.7151522, 0.0721750],
        [0.0193339, 0.1191920, 0.9503041],
    ]
)
BRADFORD = np.array(
    [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]]
)
D65 = np.array([0.95047, 1.0, 1.08883])


def academy_table(pdf):
    """Extract pp. 18–20 of the local Academy S-2008-002 v1.1 document."""
    import pymupdf

    data = pdf.read_bytes()
    if (
        sha256(data).hexdigest()
        != "3b1facd975234cc8d9060b2d9b81fb8ecb10eadf460e8f1d15ee3a32284ee903"
    ):
        raise ValueError(f"{pdf}: expected S-2008-002 v1.1 from ACES v1.0.3")
    with pymupdf.open(stream=data, filetype="pdf") as doc:
        text = " ".join(doc[i].get_text() for i in (17, 18, 19))
    records = sorted(re.findall(r"\b(\d{3})\s+(\d\.\d{4})\s+(\d\.\d{4})\s+(\d\.\d{4})", text))
    csv_text = "".join(",".join(row) + "\n" for row in records)
    read_apd(StringIO(csv_text))
    return csv_text


def libraw(path):
    """Three-channel XYZ-to-camera entries from LibRaw 0.22.3, in file units."""
    data = path.read_bytes()
    if (
        sha256(data.replace(b"\r\n", b"\n")).hexdigest()
        != "621d6a7e1a1904095d27087cf10ac7e935c6a984ec336816b79c273a8eaca768"
    ):
        raise ValueError(f"{path}: expected LibRaw 0.22.3 colordata.cpp")
    text = re.sub(r"/\*.*?\*/|//[^\n]*", "", data.decode(), flags=re.S)
    records = re.findall(r'LIBRAW_CAMERAMAKER_(\w+),\s*"([^"]+)"\s*,[^{}]+\{([^}]+)\}', text)
    result = {}
    for maker, model, values in records:
        numbers = np.fromstring(values.strip(), sep=",")
        if numbers.size == 9:
            result[f"{maker} {model}"] = numbers.reshape(3, 3)
    return result


def srgb_to_ap1(white):
    cones = BRADFORD @ white
    adapt = np.linalg.solve(BRADFORD, np.diag((BRADFORD @ AP1.sum(1)) / cones) @ BRADFORD)
    return np.linalg.solve(AP1, adapt @ SRGB)


def camera_basis(matrices, white):
    """LibRaw row normalization and the decoder's float32 rounding point."""
    return srgb_to_ap1(white) @ np.linalg.inv(rows(matrices @ SRGB)).astype("f4")


def grid(path, channels, *, header=None, wavelengths=WAVELENGTH):
    with path.open(encoding="utf-8") as f:
        if header and f.readline().strip() != header:
            raise ValueError(f"{path}: expected {header}")
        table = np.loadtxt(f, delimiter=",", ndmin=2)
    if table.shape[1] != channels + 1 or not np.all(np.diff(table[:, 0]) > 0):
        raise ValueError(f"{path}: expected nm followed by {channels} columns")
    data = table[np.isin(table[:, 0], wavelengths)]
    if (
        not np.array_equal(data[:, 0], wavelengths)
        or not np.isfinite(data).all()
        or np.any(data < 0)
    ):
        raise ValueError(f"{path}: expected finite nonnegative samples on the study grid")
    return data[:, 1:]


def sensitivity(path, *, revised):
    """Read one rawtoaces-data camera in study wavelength order."""
    try:
        record = read(path)
        license_id = record["header"]["license"]
        spectral = record["spectral_data"]
        channels = spectral["index"]["main"]
        samples = spectral["data"]["main"]
        wavelengths = [str(nm) for nm in WAVELENGTH]
        values = np.asarray([samples[nm] for nm in wavelengths])
    except (KeyError, TypeError, ValueError) as error:
        raise ValueError(f"{path}: invalid rawtoaces camera: {error}") from error
    if not isinstance(license_id, str) or not license_id.strip():
        raise ValueError(f"{path}: expected a camera license")
    if not revised and license_id != "Apache-2.0":
        raise ValueError(f"{path}: expected Apache-2.0 camera license")
    if (
        spectral.get("units") != "relative"
        or channels != ["R", "G", "B"]
        or len(samples) != len(wavelengths)
        or values.shape != (len(wavelengths), 3)
        or values.dtype.kind not in "iuf"
        or not np.isfinite(values).all()
        or np.any(values < 0)
        or not np.all(values.any(axis=0))
    ):
        raise ValueError(f"{path}: expected positive RGB responses on the 380:5:780 nm grid")
    return values.astype(float, copy=False)


def camera_pairs():
    with (STUDY / "cameras.csv").open(newline="") as stream:
        return list(csv.DictReader(stream))


def cameras(source, *, revised=False):
    raw = libraw(source / "colordata.cpp")
    pairs = camera_pairs()
    matrices = np.stack([raw[row["libraw"]] for row in pairs])
    # Even replacement spectra must keep the same matrix order. The Frontier
    # band fit, for example, uses the GFX 100 sensitivity at position 22.
    if (
        sha256(matrices.astype("<f8").tobytes()).hexdigest()
        != "a22857f33c506c685d94fa125953322627b06e19357bfc73d2c414033cd91aac"
    ):
        raise ValueError("unexpected camera matrices or ordering; check cameras.csv")
    spectra = np.stack([sensitivity(source / row["source"], revised=revised) for row in pairs])
    if (
        not revised
        and sha256(spectra.astype("<f8").tobytes()).hexdigest()
        != "897a9f0189f9743f960c78098c5e661e7773847db9033c722275e1f632db7e6f"
    ):
        raise ValueError(
            "unexpected camera spectra or ordering; check cameras.csv and source versions"
        )
    return matrices, spectra


def uv(xyz):
    x, y, z = xyz
    return np.array([4 * x, 6 * y]) / (x + 15 * y + 3 * z)


def temperature(light, observer):
    """Closest Planckian chromaticity in CIE 1960 uv, on the same 81 samples."""
    from scipy.optimize import minimize_scalar

    xyz = light @ observer
    target = uv(xyz * (100 / xyz[1]))

    def distance(k):
        power = WAVELENGTH.astype(float) ** -5 / np.expm1(1.4388e7 / (WAVELENGTH * k))
        return np.sum((uv((power / power.max()) @ observer) - target) ** 2)

    return minimize_scalar(distance, bounds=(1800, 15000), method="bounded").x


def tilt(light, observer, kelvin):
    """Preserve the two numerical recipes used for the pooled and cool families."""
    from scipy.optimize import brentq, minimize_scalar

    if kelvin <= 6000:
        slope = WAVELENGTH.astype(float) ** -1 - 1 / 560
        scale = 1000
    else:
        slope = 1000 / WAVELENGTH - 1000 / 560
        scale = 1

    def residual(b):
        return temperature(light * np.exp(b * slope * scale), observer) - kelvin

    if kelvin <= 6000:
        b = minimize_scalar(lambda x: residual(x) ** 2, bounds=(-9, 9), method="bounded").x
    else:
        # The squared objective plateaus at the upper limit of the CCT search.
        b = brentq(residual, -9, 9)
    if abs(residual(b)) >= 0.05:
        raise ValueError(f"failed to tilt phosphor spectrum to {kelvin} K")
    result = light * np.exp(b * slope * scale)
    return result / result.max()


def warm_lights():
    import colour

    return np.stack([colour.SDS_ILLUMINANTS[name].values for name in ("LED-V1", "LED-V2")])


def white_lights(source, observer):
    spectra = grid(source / "IESTM30_15_Sspds.dat", 318)
    if (
        sha256(spectra.astype("<f8").tobytes()).hexdigest()
        != "3fb43a6480554662c167ac322384c31c63c48c245a9b1480dfcac447e498bff7"
    ):
        raise ValueError("unexpected TM-30-15 source spectra or column order")
    phosphors = spectra[:, [174, 175, 254, 286, 295, 296]].T
    tilted = [
        tilt(p, observer, k) for k in (4000, 5000, 6000, 6500, 9000, 11000) for p in phosphors
    ]
    return np.vstack([warm_lights(), tilted])


def emitters(path):
    nm = np.arange(400, 721, 5)
    data = grid(path, 6, header="nm,r1,g1,b1,r2,g2,b2", wavelengths=nm)
    if np.any(data.sum(0) == 0):
        raise ValueError(f"{path}: each emitter needs positive power")
    bands = np.zeros((2, len(WAVELENGTH), 3))
    bands[:, np.isin(WAVELENGTH, nm)] = data.reshape(len(nm), 2, 3).transpose(1, 0, 2)
    return bands


def balanced(css, matrices, day):
    # The matrix features discard row gains. For simultaneous emitters those
    # gains affect the inferred balance of the three LEDs at the empty gate.
    gains = (matrices / 10000) @ D65
    flux = (css * day[:, None]).sum(1)
    if np.any(flux <= 0) or np.any(gains <= 0):
        raise ValueError("each camera channel needs positive D65 response")
    return css / flux[:, None, :] * gains[:, None, :]


def nominal_bands():
    peaks = np.array([[665, 525, 455], [650, 540, 450]])
    fwhm = np.array([20, 35, 22])
    return np.exp(-0.5 * ((WAVELENGTH[:, None] - peaks[:, None]) * 2.35482 / fwhm) ** 2)


def banks(source, *, nominal=False, measured_edge=False, revised=False):
    from .projection import standards

    standard = standards()
    raw, css = cameras(source, revised=revised)
    # The scanner training used the sum of the rounded sRGB primaries.
    camera = camera_basis(raw, SRGB.sum(1))
    bands = nominal_bands() if nominal else emitters(source / "emitters.csv")
    bank = dict(camera=camera, css=css, white=white_lights(source, standard[:, 1:4]), bands=bands)
    d55, day = standard[:, 4:6].T
    rgb_css = css.copy()
    if not (nominal or measured_edge):
        # The simultaneous study recovered sensitivities under LED-B5, which
        # has zero power at 380 nm. Its D55 substitution used the 385 nm ratio.
        # This affects empty-gate gains even though film support starts at 400.
        rgb_css[:, 0] *= d55[0] / d55[1]
    return {
        "bank": bank,
        "rgb-bank": dict(
            camera=camera,
            css=balanced(rgb_css, raw, day),
            bands=bands if nominal else np.vstack([bands, nominal_bands()]),
        ),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--academy", type=Path, help="also write apd.csv from local S-2008-002.pdf")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument(
        "--revised-sensitivities",
        action="store_true",
        help="allow replacement rawtoaces JSON spectra with their own licenses in the same slots",
    )
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--nominal-bands",
        action="store_true",
        help="use two synthetic RGB sets instead of the private emitter fits",
    )
    mode.add_argument(
        "--measured-edge",
        action="store_true",
        help="use measured 380 nm sensitivities instead of replaying the simultaneous study",
    )
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            results = banks(
                args.source,
                nominal=args.nominal_bands,
                measured_edge=args.measured_edge,
                revised=args.revised_sensitivities,
            )
        apd = academy_table(args.academy) if args.academy else None
        args.output.mkdir(parents=True)
        if apd:
            notice = "NOTICE-Academy-APD.txt"
            (args.output / notice).write_bytes((ROOT / "assets/spektrafilm" / notice).read_bytes())
            (args.output / "apd.csv").write_text(apd, encoding="ascii")
        for name, arrays in results.items():
            np.savez(args.output / f"{name}.npz", **arrays)
            for key, value in arrays.items():
                print(name, key, sha256(value.astype("<f8").tobytes()).hexdigest())
    except (
        OSError,
        ValueError,
        KeyError,
        IndexError,
        ImportError,
        FloatingPointError,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
