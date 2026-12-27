"""Measure RGB reconstruction error against direct exposure to supplied spectra."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import zlib

import numpy as np

from .materials import LIBRARY, ROOT, material_ids, read, unique_fields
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


def checked(path, digest):
    data = path.read_bytes()
    if sha256(data).hexdigest() != digest:
        raise ValueError(f"{path} does not match the formation catalogue")
    return data


def evaluate(directory, samples, negatives, exposures):
    available = material_ids(read(LIBRARY / "catalogue.json"), "negative")
    manifest = read(exposures / "provenance.json")

    def unpack(filename):
        data = checked(exposures / filename, manifest["files"][filename])
        return zlib.decompress(data)

    formation = json.loads(unpack("catalog.json.z"))
    profiles = {p["id"]: p for p in formation["negative"]}
    if directory is not None:
        catalogue, irradiance, remaps = load_catalogue(directory)
        stocks = {p["id"]: p for p in catalogue["negative"]}
    measured, xyz = measurements(samples)
    # XYZ is already referred to the stock white. The AP1 conversion and its
    # inverse cancel. Reconstruct once, before projecting onto any stock.
    results = {}
    for name in negatives:
        if name in results:
            raise ValueError(f"duplicate profile: {name}")
        if name not in available or name not in profiles:
            raise ValueError(f"unknown stock: {name}")
        # Compare with the same bare sensitivity that produced the candidate.
        path = LIBRARY / "negative" / (name + ".json")
        digest = manifest["source_sha256"][path.relative_to(ROOT).as_posix()]
        stock = json.loads(checked(path, digest), object_pairs_hook=unique_fields)
        profile = profiles[name]
        bare = np.asarray(stock["response"]["sensitivity"])
        illuminant = stock["calibration"]["illuminant"]
        white = np.sum(profile["matrix"], axis=1)
        if not np.allclose(xyz[0], white, rtol=0, atol=1e-5):
            raise ValueError(f"{name}: use the reference illuminant {illuminant}")
        results[name] = {}
        if directory is not None:
            reference = stocks[name]
            if reference["illuminant"] != illuminant:
                raise ValueError(f"{name}: reference illuminants differ")
            if len(results) == 1:
                recovered = reconstruct(xyz, irradiance, remaps[reference["illuminant"]])
            for model, response in [("catalogue", reference["sensitivity"]), ("bare", bare)]:
                results[name][model] = exposure_error(measured, recovered, bare, response)
        data = unpack(profile["exposure_file"])
        size = formation["spectra_size"]
        table = np.frombuffer(data, "<f4").reshape(size, size, 3)
        projected = np.stack([sample_table(row, table) for row in xyz])
        results[name]["formation"] = exposure_error(measured, projected, bare, np.eye(3))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "samples", type=Path, help="CSV: nm, xbar, ybar, zbar, light, reflectances…"
    )
    parser.add_argument("negatives", nargs="+", help="negative material IDs")
    parser.add_argument(
        "--catalogue", type=Path, help="also compare matching Hanatos source profiles"
    )
    parser.add_argument(
        "--exposures", type=Path, default=ROOT / "assets/formation", help="formation directory"
    )
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            results = evaluate(args.catalogue, args.samples, args.negatives, args.exposures)
    except (ValueError, KeyError, OSError, FloatingPointError, zlib.error) as error:
        parser.error(str(error))

    print("log10 exposure error: RMS / 95th absolute, pooled over samples and layers")
    for name in next(iter(results.values())):
        by_stock = {stock: scores[name] for stock, scores in results.items()}
        by_stock["pooled"] = np.concatenate(list(by_stock.values()))
        for stock, errors in by_stock.items():
            rms = np.sqrt(np.mean(errors**2))
            print(f"{name} {stock}: {rms:.5f} / {np.percentile(abs(errors), 95):.5f}")


if __name__ == "__main__":
    main()
