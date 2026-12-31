"""Prepare the still-negative chart refinement. See studies/film-basis for sources."""

import argparse
from hashlib import sha256
from pathlib import Path
import re

import numpy as np

from .benchmarks.athanor import SERIES, chart, frames, lamp
from .fit import normalize, rows
from .materials import ROOT, read
from .projection import standards
from .scanner_inputs import AP1, BRADFORD, D65, camera_basis, libraw

SCAN = ROOT / "assets/scan"
FITS = ROOT / "studies/film-basis/fits.json"
LEGACY = "105c8ed2b3099c9d5d49b03935a044a2c14c0eb5512983fc045fb40932621778"
ACADEMY = "06396c57a96099bdaa6216c03ce8e1d72a8389a90856125f68709ea6f5720314"
PORTRA_SG = [
    ("hal_portra", [0], "e77ff3ce56fc0e4645e2f6636c9b582dfe672dcd125eaa0b1360850a3c933f5c"),
]


def checked(path, digest):
    data = path.read_bytes()
    if sha256(data).hexdigest() != digest:
        raise ValueError(f"{path}: expected SHA-256 {digest}")
    return data


def simulation_fits():
    return {
        name: np.array([pair["density"], pair["exposure"]], "<f8")
        for name, pair in read(FITS).items()
    }


def seed():
    """Restrain only the joint shift, then use the historical Rust precision."""
    fits = simulation_fits()
    mixed, directional = fits["mixed_joint"], fits["s4_joint"]
    preference = fits["s4_kodak"] - directional
    values = (mixed + 0.25 * (directional - mixed) + preference).round(12)
    if (
        sha256(values.tobytes()).hexdigest()
        != read(SCAN / "provenance.json")["basis"]["seed_numeric_sha256"]
    ):
        raise ValueError("unexpected restrained S4 seed")
    return values


def transforms():
    """Row-vector AP1 to native Bradford cones and D65-adapted XYZ."""
    cones = (BRADFORD @ AP1).T
    gain = (BRADFORD @ D65) / cones.sum(0)
    return cones, (cones * gain) @ np.linalg.inv(BRADFORD.T)


def predict(coefficients, features, kelvin):
    """Project the camera features, then interpolate the two white-light knots."""
    if not 4070 <= kelvin <= 5600:
        raise ValueError("chart scan light outside the study interpolation interval")
    weight = (1 / kelvin - 1 / 4070) / (1 / 5600 - 1 / 4070)
    knots = np.tensordot(np.r_[1, features.ravel()], coefficients, axes=1)
    return knots[1] + weight * (knots[2] - knots[1])


def legacy_inverse(measured, model):
    """The ce63977c inverse selects supported observations, never fitted densities."""
    forward, bend = model
    gain = np.prod(0.6 * forward.sum(1)) ** (1 / 3) / 0.5
    density = measured @ np.linalg.inv(forward).T * gain

    def quadratic(q):
        red = q[..., 0] - q[..., 1]
        blue = q[..., 2] - q[..., 1]
        return np.stack([red**2, red * blue, blue**2], axis=-1) @ bend.T

    # Squared chromatic Hessian norm controls extrapolation off the neutral axis.
    u = np.array([1, -1, 0]) / np.sqrt(2)
    v = np.array([1, 1, -2]) / np.sqrt(6)
    a, b, both = quadratic(np.stack([u, v, u + v])) @ np.stack([u, v]).T
    cross = both - a - b
    hessian = 4 * (np.outer(a, a) + np.outer(b, b)) + 2 * np.outer(cross, cross)
    rate = np.linalg.eigvalsh(hessian)[-1]
    chroma = density - density.mean(-1, keepdims=True)
    radius = rate * np.sum(chroma**2, axis=-1, keepdims=True)
    return density + quadratic(density) / (1 + radius**2) ** 0.25


def net_apd(measured, model):
    """Invert the forward polynomial at the chart samples to convergence."""
    linear, squares, products = np.split(model, 3)
    rg, gb, br = products

    def residual(x):
        r, g, b = np.moveaxis(x, -1, 0)
        terms = np.stack([r, g, b, r * r, g * g, b * b, r * g, g * b, b * r], axis=-1)
        return terms @ model - measured

    x = measured.copy()
    for _ in range(7):
        r, g, b = np.moveaxis(x[..., None], -2, 0)
        mixed = np.stack([rg * g + br * b, rg * r + gb * b, gb * g + br * r], axis=-2)
        jacobian = linear + squares * (2 * x[..., None]) + mixed
        x -= np.linalg.solve(jacobian.swapaxes(-1, -2), residual(x)[..., None])[..., 0]
    if not np.max(np.abs(residual(x))) < 2e-10:
        raise ValueError("chart scanner inversion did not converge")
    return x


def balance(density, luminance, grey):
    selected = grey & (luminance > 0.05)
    log = np.log10(luminance[selected])
    log -= log.mean()
    slopes = np.einsum("p,fpc->fc", log, density[:, selected]) / (log @ log)
    if not np.all(slopes > 0):
        raise ValueError("expected rising grey ramps in every channel")
    return density / normalize(slopes[:, None], 1)


def trajectory(luminance, grey):
    """Bin sorted grey patches; interpolate in log light only between bin centres."""
    index = np.flatnonzero(grey)
    groups = np.array_split(index[np.argsort(luminance[index])], min(len(index), 24))
    log = np.log2(luminance)
    centers = np.array([log[group].mean() for group in groups])
    if not np.all(np.diff(centers) > 0):
        raise ValueError("expected increasing grey levels")
    bins = np.stack([np.isin(np.arange(len(log)), group) / len(group) for group in groups])
    interpolate = np.column_stack([np.interp(log, centers, v) for v in np.eye(len(groups))])
    return bins, interpolate, (log >= centers[0]) & (log <= centers[-1])


def selections(names, reflectance, d65_observer, hr):
    # The basis study defined colour by D65 chroma, not the file's D50 LAB_C.
    xyz = reflectance @ d65_observer
    f = np.where(xyz > (6 / 29) ** 3, np.cbrt(xyz), xyz * (29 / 6) ** 2 / 3 + 4 / 29)
    chroma = np.hypot(500 * (f[:, 0] - f[:, 1]), 200 * (f[:, 1] - f[:, 2]))
    grey = chroma < 4 if hr else np.isin(names, ["45", "55", "65", "75", "85", "95"])
    return grey, chroma >= 4


def scanners(camera_source, legacy, candidate):
    camera = camera_basis(libraw(camera_source)["Sony ILCE-7M4"], D65)
    features = rows(np.linalg.inv(camera))
    provenance = read(SCAN / "provenance.json")
    temperature = provenance["basis"]["chart_light_kelvin"]
    if candidate is None:
        fitted = checked(
            SCAN / "characterization.f64", provenance["scanner"]["characterization_sha256"]
        )
    else:
        fitted = candidate.read_bytes()
        print("candidate scanner", sha256(fitted).hexdigest())
    scanner = predict(np.frombuffer(fitted, "<f8").reshape(10, 7, 9, 3), features, temperature)
    old = np.frombuffer(checked(legacy, LEGACY), "<f8").reshape(10, 13, 3, 3)
    screen = predict(old[:, :12].reshape(10, 6, 2, 3, 3), features, temperature)
    return screen, scanner


def density_matrix(path):
    """Read the ADX transform's row-vector CDD_TO_CID as output rows."""
    source = path.read_text(encoding="utf-8")
    match = re.search(r"const float CDD_TO_CID\[3\]\[3\]\s*=\s*\{([^;]+)\};", source)
    if not match:
        raise ValueError(f"{path}: missing CDD_TO_CID in ADX10 CTL")
    data = re.findall(r"\{([^{}]+)\}", match[1])
    matrix = np.array([line.split(",") for line in data], dtype="<f8").T
    if matrix.shape != (3, 3) or sha256(matrix.tobytes()).hexdigest() != ACADEMY:
        raise ValueError(f"{path}: expected the pinned ADX10 CDD_TO_CID matrix")
    return matrix


def prepare(root, camera_source, legacy, academy, candidate):
    cones, xyz = transforms()
    bank = {"seed": seed(), "ap1_to_bradford": cones, "ap1_to_xyz_d65": xyz}
    screen, scanner = scanners(camera_source, legacy, candidate)
    reference = density_matrix(academy)

    standard = standards()
    cmf, d55 = standard[:, 1:4], standard[:, 4]
    d65_observer = rows((cmf * standard[:, 5:6]).T).T
    target_matrix = np.linalg.inv(AP1.T)
    lights = {"LED": lamp(root, "LED"), "D55": d55, "GE": lamp(root, "GE")}
    # Retain series order for the least-squares reduction.
    groups = {series[0][0]: (*key, series) for key, series in SERIES.items()}
    groups["p07"] = ("portra_400", "SG", "LED", PORTRA_SG)
    for group in (
        "gold_hr1",
        "gold_led_sg",
        "gold_day_sg",
        "portra_hr1",
        "portra_a_sg",
        "ultramax_hr1",
        "um_sg",
        "p07",
    ):
        stock, test, source, series = groups[group]
        names, _, reflectance = chart(root, test)
        grey, colour_patch = selections(names, reflectance, d65_observer, test == "HR-1")
        light = lights[source]
        tristimulus = (reflectance * light) @ cmf / (light @ cmf[:, 1])
        y = tristimulus[:, 1]
        placement = grey & (y > 0.10) & (y < 0.45)
        ap1 = tristimulus @ target_matrix
        gain = 0.18 * cones.sum(0) / (ap1[placement].mean(0) @ cones)
        target = ((ap1 @ cones) * gain) @ np.linalg.inv(cones)
        bins, interpolate, inside = trajectory(target @ xyz[:, 1], grey)

        measured = np.stack(list(frames(root, series, names))).clip(0, 38)
        old_density = balance(legacy_inverse(measured, screen), y, grey)
        density = balance(net_apd(measured, scanner), y, grey)
        valid = np.broadcast_to(colour_patch, density.shape[:2])
        supported = valid & inside & (y > 0.025) & (old_density.max(-1) < 1.55)
        supported &= (old_density @ reference.T).min(-1) > 0.08
        prefix = stock.split("_")[0] + "/" + group + "/"
        print(prefix, len(measured), supported.sum())
        fields = dict(
            density=density,
            placement=placement,
            target=target,
            supported=supported,
            valid=valid,
            bins=bins,
            interpolate=interpolate,
        )
        bank.update({prefix + key: value.astype(float) for key, value in fields.items()})
    return bank


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("athanor", type=Path)
    parser.add_argument("--libraw", type=Path, required=True, help="LibRaw 0.22.3 colordata.cpp")
    parser.add_argument("--legacy", type=Path, required=True, help="ce63977c characterization.f64")
    parser.add_argument("--academy", type=Path, required=True, help="ACEScsc.ADX10_to_ACES.ctl")
    parser.add_argument(
        "--scanner", type=Path, help="candidate characterization.f64 for fitted densities only"
    )
    parser.add_argument("--output", type=Path, required=True, help="fresh charts NPZ file")
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            bank = prepare(args.athanor, args.libraw, args.legacy, args.academy, args.scanner)
        with args.output.open("xb") as stream:
            np.savez_compressed(stream, **bank)
    except (OSError, ValueError, FloatingPointError, KeyError, np.linalg.LinAlgError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
