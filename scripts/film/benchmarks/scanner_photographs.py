"""Compare RGB acquisitions against selected planes of the same Trichroma negatives."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import csv
from hashlib import sha256
from io import BytesIO
from pathlib import Path
import sys
from zipfile import BadZipFile, ZipFile

import numpy as np

from ..scanner_inputs import D65, camera_basis
from .scanner import installed

# First red exposure in each archive, then count of common scenes. Scanlight
# includes one extra Fuji and Vision3 scene at the start of those sequences.
STOCKS = {
    "Fuji 200": (69, 31, 4),
    "Kodak ColorPlus 200": (34, 4, 6),
    "Kodak Gold 200": (6, 10, 7),
    "Kodak Portra 800": (85, 43, 6),
    "Kodak Vision3 500T": (45, 22, 5),
}
ARCHIVES = {
    "SCANLIGHT": "a5b81edb47479680d3549f6935fa16b5d9f5e4cbda43a24afbee7f44d2c6ad26",
    "CUTE-NEW-DESIGN": "bc10200190edcb57ab64d671fa2e182a00c303ce2d6b1894eeed13ea10516712",
}


def decode(archive, name):
    import rawpy

    with rawpy.imread(BytesIO(archive.read(name))) as raw:
        image = raw.raw_image_visible[:8704, :11648]
        if (
            image.shape != (8704, 11648)
            or not np.array_equal(raw.raw_pattern, [[0, 1], [3, 2]])
            or len(set(raw.black_level_per_channel)) != 1
        ):
            raise ValueError(f"{name}: expected GFX100 RGGB mosaic with a common black level")
        # Average 64x64 cells without white balance, mixing the two greens equally.
        columns = image.reshape(136, 32, 2, 11648).sum(axis=1, dtype=np.uint32)
        planes = columns.reshape(136, 2, 182, 32, 2).sum(axis=3) / 1024
        red, green, other, blue = planes.transpose(1, 3, 0, 2).reshape(4, 136, 182)
        return np.stack([red, (green + other) / 2, blue], -1) - raw.black_level_per_channel[0]


def measurements(raw, flat, primary):
    """Last two axes are exposure and sensor. Combine flux before flat correction."""
    selected = np.diagonal(raw, axis1=-2, axis2=-1) / np.diagonal(flat, axis1=-2, axis2=-1)
    summed = raw.sum(-1) / flat.sum(-1)
    simultaneous = (raw / primary[:, None]).sum(-2) / (flat / primary[:, None]).sum(-2)
    return np.stack([selected, summed, simultaneous], axis=-2)


def densities(raw, flat):
    primary = np.diag(flat[60:75, 80:100].mean((0, 1)))
    light = measurements(raw, flat, primary)
    # Use the same clear rebate for all methods. Reject open gate by green
    # transmission; retain three bright columns after suppressing edge markings.
    edges = np.median(light[30:102, np.r_[12:20, 161:170]], axis=0)
    green = edges[:, 0, 1]
    valid = edges[(green > 0) & (green < 0.30)]
    if len(valid) < 3:
        raise ValueError("could not measure clear rebate")
    base = np.median(valid[valid[:, 0, 1].argsort()[-3:]], axis=0)
    picture = light[22:112, 26:156].reshape(-1, 3, 3)
    return np.log10(base / picture).clip(0, 38)


def photographs(directory, lamp):
    path = directory / f"Trichroma_Frontier_vs_NarrowbandLights_{lamp}.zip"
    scanlight = lamp == "SCANLIGHT"
    with ZipFile(path) as archive, ThreadPoolExecutor(max_workers=3) as pool:
        members = sorted(archive.infolist(), key=lambda entry: entry.filename)
        manifest = "".join(
            f"{f.filename} {f.CRC}\n" for f in members if f.filename.endswith(".raf")
        )
        if sha256(manifest.encode()).hexdigest() != ARCHIVES[lamp]:
            raise ValueError(f"{path}: unexpected RAF names or checksums")

        def triple(folder, start, channels):
            names = [f"{folder}/{c}DSCF{start + i:04}.raf" for i, c in enumerate(channels)]
            return np.stack(list(pool.map(lambda name: decode(archive, name), names)), axis=-2)

        root = lamp.replace("-", " ")
        suffix = "/RGB" if scanlight else ""
        flat = triple(f"{root}/FLATS{suffix}", 7, ["", "", ""])
        for stock, (scan, cute, count) in STOCKS.items():
            take = "/scan 2" if scanlight and stock == "Kodak ColorPlus 200" else ""
            folder = f"{root}/{stock}{take}{suffix}/RAW"
            first, step = (scan, 4) if scanlight else (cute, 3)
            frames = []
            for i in range(count):
                raw = triple(folder, first + i * step, ["R/", "G/", "B/"])
                frames.append(densities(raw, flat))
            yield stock, np.stack(frames)


def inverse(sensor, model):
    """Four bounded-tangent Newton steps as in the scanner inverse (row vectors)."""
    linear = np.linalg.inv(model[:3])
    rr, gg, bb, rg, gb, br = model[3:] @ linear
    y = sensor @ linear
    x = y
    for _ in range(4):
        r, g, b = np.split(x, 3, axis=-1)
        derivative = np.stack(
            [
                2 * r * rr + g * rg + b * br,
                2 * g * gg + b * gb + r * rg,
                2 * b * bb + r * br + g * gb,
            ],
            axis=-2,
        )
        norm = np.linalg.norm(derivative, axis=(-2, -1))
        scale = (1 + 5 * np.maximum(norm - 0.7, 0) ** 2) ** -0.5
        tangent = derivative * scale[..., None, None]
        rhs = y + 0.5 * np.einsum("...i,...ij->...j", x * scale[..., None], tangent)
        x = np.linalg.solve(np.eye(3) + tangent.swapaxes(-1, -2), rhs[..., None])[..., 0]
    return x


def held_out(prediction, reference):
    """Fit each channel's scale on the other frames of this stock and lamp."""

    def other_frames(product):
        totals = product.sum(axis=1, keepdims=True)
        return totals.sum(0) - totals

    return prediction * other_frames(prediction * reference) / other_frames(prediction**2)


def scores(measured, reference, model):
    prediction = inverse(measured, model)
    gap = prediction - reference
    adjusted = held_out(prediction, reference) - reference
    if not np.isfinite(adjusted).all():
        raise ValueError("nonfinite density residual")
    per_frame = np.mean(adjusted**2, axis=(1, 2))
    return np.sqrt(np.mean(gap**2)), np.percentile(abs(gap), 95), per_frame


def report(args):
    # LibRaw 0.22.3 Fujifilm GFX 100.
    gfx = camera_basis(
        np.array([[16212, -8423, -1583], [-4336, 12583, 1937], [-195, 726, 6199]]), D65
    )
    _, models = installed(
        gfx, coefficients=args.coefficients, simultaneous=args.simultaneous, summed=args.summed
    )
    models = {name: model.reshape(9, 3) for name, model in models.items()}
    yield [
        "lamp",
        "stock",
        "capture",
        "model",
        "frames",
        "rms",
        "p95_abs",
        "held_rms",
        "held_wins_vs_gfx",
        "held_wins_vs_srgb",
    ]
    for lamp in ARCHIVES:
        for stock, samples in photographs(args.archives, lamp):
            selected, summed, simultaneous = np.moveaxis(samples, -2, 0)
            reference = inverse(selected, models["separated"])
            for capture, measured, names in [
                ("summed", summed, ["separated", "separated-srgb", "summed"]),
                ("simultaneous", simultaneous, ["separated", "simultaneous"]),
            ]:
                results = {name: scores(measured, reference, models[name]) for name in names}
                for name, (rms, tail, errors) in results.items():
                    wins = [
                        np.count_nonzero(errors < results[control][2])
                        if control in results and control != name
                        else ""
                        for control in ("separated", "separated-srgb")
                    ]
                    yield [
                        lamp,
                        stock,
                        capture,
                        name,
                        len(samples),
                        f"{rms:.7f}",
                        f"{tail:.7f}",
                        f"{np.sqrt(errors.mean()):.7f}",
                        *wins,
                    ]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archives", type=Path)
    parser.add_argument("--coefficients", type=Path, help="candidate characterization.f64")
    parser.add_argument("--summed", type=Path, help="candidate summed-rgb.f64")
    parser.add_argument("--simultaneous", type=Path, help="candidate simultaneous-rgb.f64")
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            results = list(report(args))
    except (
        OSError,
        ImportError,
        KeyError,
        BadZipFile,
        ValueError,
        FloatingPointError,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))
    csv.writer(sys.stdout, lineterminator="\n").writerows(results)


if __name__ == "__main__":
    main()
