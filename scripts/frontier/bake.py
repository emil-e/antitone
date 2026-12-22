"""Reconstruct the Frontier printer-drive response from supplied calibration files."""

import argparse
import hashlib
import io
import json
import zlib
from pathlib import Path

import numpy as np
import PyOpenColorIO as ocio
from scipy.interpolate import (
    CubicHermiteSpline,
    CubicSpline,
    PchipInterpolator,
)
from scipy.ndimage import convolve1d, map_coordinates

PROVENANCE = Path(__file__).resolve().parents[2] / "assets/frontier/provenance.json"

# Row vectors throughout. Both output references use D65.
SRGB_XYZ = np.array(
    [
        [0.4124564, 0.2126729, 0.0193339],
        [0.3575761, 0.7151522, 0.119192],
        [0.1804375, 0.072175, 0.9503041],
    ]
)
P3_XYZ = np.array(
    [
        [0.48657095, 0.22897456, 0],
        [0.26566769, 0.69173852, 0.04511338],
        [0.19821729, 0.07928691, 1.04394437],
    ]
)
RGB_LMS = np.array(
    [
        [0.4122214708, 0.5363325363, 0.0514459929],
        [0.2119034982, 0.6806995451, 0.1073969566],
        [0.0883024619, 0.2817188376, 0.6299787005],
    ]
).T
LMS_OKLAB = np.array(
    [
        [0.2104542553, 0.793617785, -0.0040720468],
        [1.9779984951, -2.428592205, 0.4505937099],
        [0.0259040371, 0.7827717662, -0.808675766],
    ]
).T


def checked(path, expected, *, text=False):
    data = path.read_bytes()
    if text:
        data = b"\r\n".join(data.splitlines()) + b"\r\n"
    if hashlib.sha256(data).hexdigest() != expected:
        raise ValueError(f"{path}: unsupported source revision")
    return data


def chart_response(args, source):
    chart = source["print_chart"]

    def rows(path, key, size):
        data = checked(path, chart[key], text=True)
        return np.loadtxt(io.BytesIO(data), usecols=range(2, 2 + size))

    drive = rows(args.device, "device_sha256", 3)
    spectra = rows(args.spectra, "spectra_sha256", 36)
    axis = np.arange(0, 257, 32).clip(max=255)
    use = np.isin(drive, axis).all(axis=1)
    _, index = np.unique(drive[use], axis=0, return_inverse=True)
    total = np.zeros((axis.size**3, 36))
    np.add.at(total, index, spectra[use])
    grid = (total / np.bincount(index)[:, None]).reshape(9, 9, 9, 36)

    def cie(path, key):
        data = checked(path, source[key]["sha256"], text=True)
        return np.loadtxt(io.BytesIO(data), delimiter=",")

    # Integrate the measured spectra under F8 and adapt the paper white to D65.
    observer = cie(args.observer, "observer")
    fluorescent = cie(args.illuminants, "illumination")
    nm = fluorescent[:, 0]
    weights = observer[np.searchsorted(observer[:, 0], nm), 1:] * fluorescent[:, 8:9]
    samples = np.stack([np.interp(nm, np.arange(380, 731, 10), v) for v in np.eye(36)])
    xyz = samples @ (weights / weights[:, 1].sum())
    white = spectra[(drive == 255).all(axis=1)].mean(axis=0) @ xyz
    bradford = np.array(
        [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]]
    ).T
    gains = (np.array([0.95047, 1, 1.08883]) @ bradford) / (white @ bradford)
    adapted = xyz @ ((bradford * gains) @ np.linalg.inv(bradford))
    # The last measured point is 255, not 256. Construct uniform cubic
    # B-spline coefficients from the natural spline on the measured knots,
    # including one outer coefficient at each end for the boundary cells.
    coeff = np.log(grid @ adapted)
    knots = np.arange(0, 257, 32)
    for dimension in range(3):
        curve = CubicSpline(axis, np.moveaxis(coeff, dimension, 0), bc_type="natural")
        core = curve(knots) - 32**2 * curve(knots, 2) / 6
        low = 2 * core[:1] - core[1:2]
        high = 6 * curve(knots[-1:]) - 4 * core[-1:] - core[-2:-1]
        coeff = np.moveaxis(np.concatenate([low, core, high]), 0, dimension)

    def log_xyz(drive):
        position = drive.reshape(-1, 3).T / 32 + 1
        values = [
            map_coordinates(plane, position, order=3, prefilter=False, mode="nearest")
            for plane in np.moveaxis(coeff, -1, 0)
        ]
        return np.stack(values, axis=-1).reshape(drive.shape)

    return log_xyz


def transform(p3, *, inverse=False):
    primaries = [0.68, 0.32, 0.265, 0.69] if p3 else [0.64, 0.33, 0.30, 0.60]
    params = [100, *primaries, 0.15, 0.06, 0.3127, 0.329]
    transform = ocio.GroupTransform(
        [
            ocio.BuiltinTransform(style="ACEScg_to_ACES2065-1"),
            ocio.FixedFunctionTransform(ocio.FIXED_FUNCTION_ACES_OUTPUT_TRANSFORM_20, params),
        ]
    )
    if inverse:
        transform.setDirection(ocio.TRANSFORM_DIR_INVERSE)
    processor = ocio.Config.CreateRaw().getProcessor(transform)
    cpu = processor.getOptimizedCPUProcessor(ocio.OPTIMIZATION_LOSSLESS)

    def apply(rgb):
        result = np.array(rgb, dtype=np.float32, order="C", copy=True)
        cpu.applyRGB(result.reshape(-1, 3))
        return result.astype(float)

    return apply


def trilinear(table, rgb):
    coords = rgb.reshape(-1, 3).T[::-1]
    planes = np.moveaxis(table, -1, 0)
    values = [map_coordinates(p, coords, order=1, mode="nearest") for p in planes]
    return np.stack(values, axis=-1).reshape(rgb.shape)


def printer_decoder(data):
    table = np.frombuffer(data, "<f4", offset=272).reshape(33, 33, 33, 3)
    table = table.astype(float).transpose(2, 1, 0, 3)
    # Recover the fictitious -1 coordinate preceding the first 8-code interval.
    for axis in range(3):
        points = np.moveaxis(table, axis, 0)
        points[0] = (8 * points[0] - points[1]) / 7
    table = np.round(table * 64) / 64
    return lambda drive: trilinear(table, (drive + 1) / 8)


def oklab(xyz):
    return np.cbrt((xyz @ np.linalg.inv(SRGB_XYZ)) @ RGB_LMS) @ LMS_OKLAB


def upper_shoulder(rgb, width):
    """Continue with unit slope at the knee, approaching 1 from below."""
    knee = 1 - width
    excess = np.maximum(rgb - knee, 0)
    return np.where(rgb > knee, 1 - width**2 / (width + excess), rgb)


def output_fit(log_xyz, decode):
    inverse = transform(False, inverse=True)
    display = transform(True)

    def target(encoded):
        rgb = upper_shoulder(encoded.clip(0, 255) / 255, 1 / 1024)
        linear = np.where(rgb <= 0.04045, rgb / 12.92, ((rgb + 0.055) / 1.055) ** 2.4)
        return oklab(display(inverse(linear)) @ P3_XYZ)

    # Separate the printer's grey trajectory from the colour residuals.
    grey = np.arange(256.0)[:, None] * np.ones(3)
    paper = oklab(np.exp(log_xyz(grey)))
    axis = paper[:, 0]
    tint = CubicSpline(axis, paper[:, 1:])
    neutral = PchipInterpolator(axis, target(decode(grey)))

    def features(drive):
        lab = oklab(np.exp(log_xyz(drive.clip(0, 255))))
        lightness = lab[..., 0].clip(axis[0], axis[-1])
        a, b = np.moveaxis((lab[..., 1:] - tint(lightness)) / 0.18, -1, 0)
        radius2 = a * a + b * b
        terms = np.stack([a, b, a * a, a * b, b * b, a * radius2, b * radius2], -1)
        value = np.mean((drive / 255) ** 8, axis=-1) ** (1 / 8)
        return neutral(lightness), terms, radius2, value

    grid = np.linspace(0, 255, 41)
    points = np.stack(np.meshgrid(grid, grid, grid), -1).reshape(-1, 3)
    base, terms, radius2, value = features(points)
    rgb = decode(points)
    error = target(rgb) - base

    # Trust unclipped near-neutral samples and retain support at the outer
    # surface. Smooth across drive levels rather than clipping the final print.
    valid = (rgb.min(axis=1) > 3) & (rgb.max(axis=1) < 252)
    weight = np.exp(-0.5 * (radius2 * 0.18**2) / 0.04**2) * valid
    weight += 0.05 * (points.max(axis=1) == 255)
    levels = np.linspace(0.01, value.max(), 29)
    fits = []
    for level in levels:
        local = np.exp(-0.5 * ((value - level) / 0.12) ** 2) * weight
        weighted = terms.T * local
        fits.append(np.linalg.solve(weighted @ terms, weighted @ error))
    coefficients = CubicSpline(levels, fits)

    def xyz(drive):
        base, terms, _, value = features(drive)
        matrix = coefficients(value.clip(levels[0], levels[-1]))
        lab = base + np.einsum("...i,...ij->...j", terms, matrix)
        lms = (lab @ np.linalg.inv(LMS_OKLAB)) ** 3
        return (lms @ np.linalg.inv(RGB_LMS)) @ SRGB_XYZ

    return xyz


def gamut(xyz):
    grey = xyz[..., 1:2].clip(0, 1)
    delta = xyz @ np.linalg.inv(P3_XYZ) - grey
    high = delta.max(axis=-1, keepdims=True) / np.maximum(1 - grey, 1e-10)
    low = -delta.min(axis=-1, keepdims=True) / np.maximum(grey, 1e-10)
    distance = np.maximum(high, low)
    excess = (distance - 0.86).clip(min=0)
    mapped = 0.86 + excess / np.sqrt(1 + (excess / (0.98 - 0.86)) ** 2)
    rgb = grey + delta * np.where(excess > 0, mapped / distance.clip(min=1e-10), 1)
    return upper_shoulder(rgb, 1 / 512).clip(0, 1)


def shaper(raw, anchor):
    # Join quantized run centres while retaining the first constant interval
    # and the original ordinate at the native grey coordinate.
    raw = raw.astype(float).clip(32, 960)
    boundaries = np.r_[0, np.flatnonzero(np.diff(raw)) + 1, len(raw)]
    centres = (boundaries[:-1] + boundaries[1:] - 1) * 0.5
    centres[0] = boundaries[1] - 1
    levels = raw[boundaries[:-1]]
    grey = np.interp(anchor, np.arange(len(raw)), raw)
    keep = (levels < 960) & (levels != grey)
    position = np.r_[centres[keep], anchor]
    order = position.argsort()
    position = position[order]
    levels = np.r_[levels[keep], grey][order]
    gaps = np.diff(position)
    secant = np.diff(levels) / gaps
    left = 2 * gaps[1:] + gaps[:-1]
    right = gaps[1:] + 2 * gaps[:-1]
    interior = (left + right) / (left / secant[:-1] + right / secant[1:])
    fit = CubicHermiteSpline(position, levels, np.r_[0, interior, secant[-1]])
    x = np.linspace(0, 1023, 129)
    span = 960 - levels[-1]
    tail = 960 - span / (1 + secant[-1] * (x - position[-1]).clip(min=0) / span)
    return np.where(x >= position[-1], tail, fit(x.clip(position[0], position[-1]))) / 32


def smooth(volume):
    weights = np.exp(-2 * np.arange(-2, 3, dtype=float) ** 2)
    weights /= sum(weights)
    for axis in range(3):
        line = np.moveaxis(volume, axis, 0)
        result = convolve1d(line, weights, axis=0, mode="nearest")
        # Odd reflection below the low endpoint; constant above the high endpoint.
        first = line[0] - line[1]
        second = line[0] - line[2]
        result[0] += weights[1] * first + weights[0] * second
        result[1] += weights[0] * first
        volume = np.moveaxis(result, 0, axis)
    return volume[::2, ::2, ::2].astype("<f4")


def response(data, offset, bank, anchors, print_xyz):
    raw = np.frombuffer(data, "<u2", count=3072, offset=bank * 0x1800).reshape(3, 1024)
    green, red, blue = [shaper(channel, anchor) for channel, anchor in zip(raw, anchors)]
    planes = np.frombuffer(data, "u1", count=3 * 32**3, offset=offset).reshape(3, 32, 32, 32)
    table = np.moveaxis(planes.astype(float), 0, -1)
    inverse = transform(True, inverse=True)
    volume = np.empty((129, 129, 129, 3))
    for start in range(0, len(blue), 8):
        slab = slice(start, start + 8)
        mesh = np.meshgrid(blue[slab], green, red, indexing="ij")
        drive = trilinear(table, np.stack(mesh[::-1], -1))
        volume[slab] = inverse(gamut(print_xyz(drive)))
    if not np.isfinite(volume).all() or volume.max() > 1024:
        raise ValueError("invalid reconstructed Frontier response")
    return smooth(volume).tobytes()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("imgp", "device", "spectra", "observer", "illuminants", "destination"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    if args.destination.exists():
        parser.error("choose a fresh output directory")

    provenance = json.loads(PROVENANCE.read_text())
    source = provenance["source"]
    data = checked(args.imgp / source["file"], source["sha256"])
    decoder = source["printer_decode"]
    decode = printer_decoder(checked(args.imgp / decoder["file"], decoder["sha256"]))
    print_xyz = output_fit(chart_response(args, source), decode)
    derivation = provenance["response_derivation"]

    args.destination.mkdir(parents=True)
    for bank, name in enumerate(("standard", "soft")):
        offset = int(source["native_cube_offsets_hex"][bank], 16)
        anchors = derivation["source_shaper_knots_GRB"][bank]
        payload = response(data, offset, bank, anchors, print_xyz)
        output = args.destination / f"density-{name}.f32.z"
        output.write_bytes(zlib.compress(payload, 9))
        checksum = hashlib.sha256(payload).hexdigest()
        print(output, checksum)
        if checksum != derivation["raw_samples_sha256"][name]:
            raise ValueError(f"{name}: reconstructed samples differ from the accepted response")


if __name__ == "__main__":
    main()
