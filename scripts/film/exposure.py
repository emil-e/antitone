"""Measure RGB reconstruction error against direct exposure to supplied spectra."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import zlib

import numpy as np

from .spectra import load_catalogue, sample_table, sample_xyz


def measurements(path):
    data = np.loadtxt(path, delimiter=",", ndmin=2)
    if data.shape[1] < 6 or not np.array_equal(data[:, 0], np.arange(380, 781, 5)):
        raise ValueError("expected 380:5:780 nm, xbar, ybar, zbar, light and at least one sample")
    if not np.isfinite(data).all() or np.any(data < 0):
        raise ValueError("observer, light and reflectances must be finite and nonnegative")
    # Use the perfect diffuser as a separate exposure anchor, never a scored sample.
    radiance = data[:, 4:5] * np.column_stack([np.ones(len(data)), data[:, 5:]])
    xyz = radiance.T @ data[:, 1:4]
    if np.any(xyz[:, 1] <= 0):
        raise ValueError("observer and light must give positive luminance for every sample")
    return radiance.T, xyz / xyz[0, 1]


def exposure_error(measured, recovered, sensitivity, effective):
    """Signed log10 H error per sample and layer, matched at the first (white) row."""
    direct = measured @ sensitivity
    predicted = recovered @ effective
    if np.any(direct <= 0) or np.any(predicted <= 0):
        raise ValueError("log exposure requires positive responses in every layer")
    return np.log10((predicted[1:] / predicted[0]) / (direct[1:] / direct[0]))


def reconstruct(xyz, irradiance, remap):
    def lookup(i, j):
        return irradiance[i, j].astype(float)

    return np.stack([sample_xyz(row, remap, lookup) for row in xyz])


def evaluate(directory, samples, profiles, formation):
    runtime = json.loads(zlib.decompress((formation / "catalog.json.z").read_bytes()))
    tables = {p["id"]: p["exposure_file"] for p in runtime["negative"]}
    catalogue, irradiance, remaps = load_catalogue(directory)
    stocks = {p["id"]: p for p in catalogue["negative"]}
    measured, xyz = measurements(samples)
    # XYZ is already referred to the stock white. The AP1 conversion and its
    # inverse cancel. Reconstruct once, before projecting onto any stock.
    results = {}
    for path in profiles:
        stock = stocks[path.stem]
        if path.stem in results:
            raise ValueError(f"duplicate profile: {path.stem}")
        source = path.read_bytes()
        if sha256(source).hexdigest() != catalogue["source_profile_sha256"][path.name]:
            raise ValueError(f"expected pinned upstream profile: {path.name}")
        white = np.sum(stock["matrix"], axis=1)
        if not np.allclose(xyz[0], white, rtol=0, atol=1e-5):
            raise ValueError(f"{path.stem}: use the reference illuminant {stock['illuminant']}")
        if not results:
            recovered = reconstruct(xyz, irradiance, remaps[stock["illuminant"]])
        log_sensitivity = json.loads(source)["data"]["log_sensitivity"]
        bare = np.nan_to_num(10 ** np.asarray(log_sensitivity, dtype=float))
        results[path.stem] = {
            name: exposure_error(measured, recovered, bare, response)
            for name, response in [("catalogue", stock["sensitivity"]), ("bare", bare)]
        }
        data = zlib.decompress((formation / tables[path.stem]).read_bytes())
        size = runtime["spectra_size"]
        table = np.frombuffer(data, "<f4").reshape(size, size, 3)
        projected = np.stack([sample_table(row, table) for row in xyz])
        results[path.stem]["formation"] = exposure_error(measured, projected, bare, np.eye(3))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "samples", type=Path, help="CSV: nm, xbar, ybar, zbar, light, reflectances…"
    )
    parser.add_argument(
        "profiles", type=Path, nargs="+", help="pinned upstream negative JSON files"
    )
    parser.add_argument("--catalogue", type=Path, default=Path("assets/spektrafilm"))
    parser.add_argument("--formation", type=Path, default=Path("assets/formation"))
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            results = evaluate(args.catalogue, args.samples, args.profiles, args.formation)
    except (ValueError, KeyError, OSError, FloatingPointError) as error:
        parser.error(str(error))

    print("log10 exposure error: RMS / 95th absolute, pooled over samples and layers")
    for name in ("catalogue", "bare", "formation"):
        by_stock = {stock: scores[name] for stock, scores in results.items()}
        by_stock["pooled"] = np.concatenate(list(by_stock.values()))
        for stock, errors in by_stock.items():
            rms = np.sqrt(np.mean(errors**2))
            print(f"{name} {stock}: {rms:.5f} / {np.percentile(abs(errors), 95):.5f}")


if __name__ == "__main__":
    main()
