"""Prepare the white/separated and simultaneous RGB training banks from local data."""

import argparse
import csv
from hashlib import sha256
from io import StringIO
from pathlib import Path
import re

import numpy as np
from scipy.optimize import brentq, minimize_scalar

from .fit import WAVELENGTH, rows
from .inputs import read_apd
from .materials import ROOT

STUDY = ROOT / "studies/scanner-characterization"
# Matrix conventions in crates/source/src/camera_basis.rs. The study pairs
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


def camera_basis(matrices, white):
    """LibRaw row normalization and the decoder's float32 rounding point."""
    cones = BRADFORD @ white
    adapt = np.linalg.solve(BRADFORD, np.diag((BRADFORD @ AP1.sum(1)) / cones) @ BRADFORD)
    to_ap1 = np.linalg.solve(AP1, adapt @ SRGB)
    return to_ap1 @ np.linalg.inv(rows(matrices @ SRGB)).astype("f4")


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


def rit(path):
    lines = path.read_text().splitlines()
    result = {}
    for i in range(0, len(lines), 4):
        name = lines[i].strip()
        samples = np.array([line.split() for line in lines[i + 1 : i + 4]], dtype=float)
        if name in result or samples.shape != (3, 33) or not np.isfinite(samples).all():
            raise ValueError(
                f"{path}: expected a unique camera and 33 readings per channel: {name}"
            )
        nm = np.arange(400, 721, 10)
        result[name] = np.stack(
            [np.interp(WAVELENGTH, nm, v, left=0, right=0) for v in samples], axis=1
        ).clip(0)
    return result


def cameras(source, *, weta_only=False, revised=False):
    raw = libraw(source / "colordata.cpp")
    database = {} if weta_only else rit(source / "camspec_database.txt")
    with (STUDY / "cameras.csv").open(newline="") as stream:
        pairs = list(csv.DictReader(stream))
    if weta_only:
        pairs = [row for row in pairs if row["source"].endswith(".csv")]
    css = []
    for row in pairs:
        key = row["source"]
        if key.endswith(".csv"):
            css.append(grid(source / key, 3, header="wavelength_nm,red,green,blue"))
        else:
            css.append(database[key])
    matrices = np.stack([raw[row["libraw"]] for row in pairs])
    spectra = np.stack(css)
    # Pin the population including the camera order, not the encoding of 49
    # upstream files. A reordering would silently change historical holdouts.
    digest = (
        "897a9f0189f9743f960c78098c5e661e7773847db9033c722275e1f632db7e6f"
        if weta_only
        else "3342053fac9de17a70df654db0ca1790c98da97cd632878c1eb90bc8f0a518e4"
    )
    if np.any(spectra.sum(axis=1) <= 0):
        raise ValueError("each camera channel needs positive sensitivity")
    if not revised and sha256(spectra.astype("<f8").tobytes()).hexdigest() != digest:
        raise ValueError(
            "unexpected camera spectra or ordering; check cameras.csv and source versions"
        )
    return matrices, spectra


def uv(xyz):
    x, y, z = xyz
    return np.array([4 * x, 6 * y]) / (x + 15 * y + 3 * z)


def temperature(light, observer):
    """Closest Planckian chromaticity in CIE 1960 uv, on the same 81 samples."""
    xyz = light @ observer
    target = uv(xyz * (100 / xyz[1]))

    def distance(k):
        power = WAVELENGTH.astype(float) ** -5 / np.expm1(1.4388e7 / (WAVELENGTH * k))
        return np.sum((uv((power / power.max()) @ observer) - target) ** 2)

    return minimize_scalar(distance, bounds=(1800, 15000), method="bounded").x


def tilt(light, observer, kelvin):
    """Preserve the two numerical recipes used for the pooled and cool families."""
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
    if nominal:
        return {"bank": bank}
    d55, day = standard[:, 4:6].T
    rgb_css = css.copy()
    if not measured_edge:
        # The simultaneous study recovered sensitivities under LED-B5, which
        # has zero power at 380 nm. Its D55 substitution used the 385 nm ratio.
        # This affects empty-gate gains even though film support starts at 400.
        rgb_css[:, 0] *= d55[0] / d55[1]
    return {
        "bank": bank,
        "rgb-bank": dict(
            camera=camera,
            css=balanced(rgb_css, raw, day),
            bands=np.vstack([bands, nominal_bands()]),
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
        help="allow replacement camera spectra at the same positions for a new fit",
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
