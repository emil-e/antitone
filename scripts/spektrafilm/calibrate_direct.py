#!/usr/bin/env python3
"""Derive a shared direct-paper exposure matrix from the authored calibration paths."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import zlib

# Small vectorized problems and multistart fitting do not benefit from BLAS threads.
os.environ["OPENBLAS_NUM_THREADS"] = "1"

import numpy as np
import PyOpenColorIO as ocio
import scipy
from scipy.optimize import least_squares, minimize

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "assets/spektrafilm"
LOOKS = ROOT / "assets/looks"
BENCHMARK = LOOKS / "direct-paper-calibration.json"
PARAMETERS = LOOKS / "direct-paper.json"
TOE = LOOKS / "reference-negative.json"
REQUIREMENTS = Path(__file__).with_name("direct-paper-requirements.txt")
# AP1 luminance row used to construct equal-luminance inputs.
AP1_Y = np.array([0.2722287168, 0.6740817658, 0.0536895174])
OFF_DIAGONAL = ~np.eye(3, dtype=bool)
IDENTITY = np.eye(3)


def read(path):
    return json.loads(path.read_bytes())


def encode(v):
    return np.where(
        v <= 0.0078125,
        0.0729055341958355 + 10.5402377416545 * v,
        (np.log2(np.maximum(v, 1e-300)) + 9.72) / 17.52,
    )


def decode(v):
    return np.where(
        v <= 0.155251141552511,
        (v - 0.0729055341958355) / 10.5402377416545,
        np.exp2(17.52 * v - 9.72),
    )


def gray(levels):
    return np.repeat(np.asarray(levels)[:, None], 3, axis=1)


def matrix(coefficients):
    out = np.zeros((3, 3))
    out[OFF_DIAGONAL] = coefficients
    return out + np.diag(1 - out.sum(axis=1))


class Display:
    def __init__(self, config):
        p = config["display_parameters"]
        group = ocio.GroupTransform(
            transforms=[
                ocio.RangeTransform(0.0, 1024.0, 0.0, 1024.0),
                ocio.BuiltinTransform("ACEScg_to_ACES2065-1"),
                ocio.FixedFunctionTransform(ocio.FIXED_FUNCTION_ACES_OUTPUT_TRANSFORM_20, p),
                ocio.RangeTransform(0.0, 1.0, 0.0, 1.0),
            ]
        )
        self.processor = ocio.Config.CreateRaw().getProcessor(group).getDefaultCPUProcessor()

        def xyz(x, y):
            return np.array([x / y, 1.0, (1.0 - x - y) / y])

        self.white = xyz(*p[-2:])
        primaries = np.stack([xyz(*p[i : i + 2]) for i in (1, 3, 5)], axis=1)
        self.rgb_to_xyz = primaries @ np.diag(np.linalg.solve(primaries, self.white))

    def lab(self, values):
        rgb = np.array(values, dtype=np.float32, copy=True, order="C")
        self.processor.applyRGB(rgb)
        relative_xyz = rgb.astype(float) @ self.rgb_to_xyz.T / self.white
        k = 6 / 29
        x, y, z = np.where(
            relative_xyz > k**3,
            np.cbrt(relative_xyz),
            relative_xyz / (3 * k**2) + 4 / 29,
        ).T
        return np.stack([116 * y - 16, 500 * (x - y), 200 * (y - z)], axis=1)


class Driver:
    def __init__(self, parameters):
        # Read the same compression ratios as Rust, not its fitted coefficients.
        self.knee = parameters["knee_ratio"]
        self.floor = parameters["floor_ratio"]
        if not 0 < self.floor < self.knee < 1:
            raise ValueError("invalid record compression ratios")
        toe = read(TOE)
        self.toe = toe["toe"]
        self.pivot = toe["gray"]
        self.threshold = toe["knee"]
        self.slope = toe["gamma"] / (self.toe * np.log(10))
        self.gray_density = self.density(self.pivot)

    def density(self, v):
        log_record = np.log(np.maximum(v, 1e-300) / self.threshold)
        return np.logaddexp(0, self.toe * log_record) * self.slope

    def offsets(self, inputs, exposure_matrix):
        records = inputs @ exposure_matrix.T
        peak = records.max(axis=1, keepdims=True)
        ratio = np.divide(records, peak, where=peak > 0, out=np.ones_like(records))
        width = self.knee - self.floor
        weak = peak * (self.floor + width * np.exp(np.minimum(ratio - self.knee, 0) / width))
        return self.gray_density - self.density(np.where(ratio < self.knee, weak, records))


class Paper:
    def __init__(self, spec, size, display, driver):
        self.id = spec["id"]
        self.axis = spec["log_exposure"]
        self.curves = np.asarray(spec["density_curves"])
        self.low = np.asarray(spec["scanner_min"])
        self.high = np.asarray(spec["scanner_max"])
        self.gray = np.asarray(spec["positive_gray_logH"])
        self.scanner_file = ASSETS / spec["scanner_file"]
        self.table = np.frombuffer(zlib.decompress(self.scanner_file.read_bytes()), "<f4")
        self.table = self.table.reshape((size, size, size, 3))
        self.size = size
        self.display = display
        self.driver = driver

    def density_to_lab(self, density):
        position = np.clip((density - self.low) / (self.high - self.low), 0, 1) * (self.size - 1)
        start = np.clip(position.astype(int) - 1, 0, self.size - 4)
        x = position - start
        taps = range(4)
        weights = np.stack(
            [np.prod([(x - j) / (i - j) for j in taps if j != i], axis=0) for i in taps],
            axis=-1,
        )
        index = start[..., None] + np.arange(4)
        block = self.table[
            index[:, 0, :, None, None], index[:, 1, None, :, None], index[:, 2, None, None, :]
        ]
        carrier = np.einsum(
            "nijkc,ni,nj,nk->nc", block, weights[:, 0], weights[:, 1], weights[:, 2], optimize=False
        )
        return self.display.lab(decode(carrier))

    def render(self, inputs, exposure_matrix):
        h = self.gray + self.driver.offsets(inputs, exposure_matrix)
        density = np.stack(
            [np.interp(h[:, i], self.axis, self.curves[:, i]) for i in range(3)], axis=1
        )
        return self.density_to_lab(density)

    def reference_curve(self, grid, neutral_inverse):
        physical = self.render(decode(gray(grid)), IDENTITY)[:, 0]
        level, code = neutral_inverse
        if physical.min() < level[0] or physical.max() > level[-1]:
            raise ValueError(f"{self.id}: neutral ramp is outside the reference display")
        self.contrast_grid = grid
        self.contrast = np.interp(physical, level, code)
        midpoints = (grid[:-1] + grid[1:]) * 0.5
        x = decode(gray(midpoints))
        error = float(np.max(abs(self.render(x, IDENTITY)[:, 0] - self.reference(x)[:, 0])))
        if error > 0.003:
            raise ValueError(f"{self.id}: neutral contrast match error {error:g} L*")
        return error

    def reference(self, x):
        # Apply one contrast curve independently, without transferring neutral tint.
        return self.display.lab(decode(np.interp(encode(x), self.contrast_grid, self.contrast)))

    def reachable(self, targets, inset, tolerance):
        span = self.high - self.low
        preceding = np.full(3, 0.5)
        keep = []
        for target in targets:
            best = np.inf
            for start in (preceding, np.full(3, 0.5), np.full(3, 0.2), np.full(3, 0.8)):
                fit = least_squares(
                    lambda x: self.density_to_lab((self.low + x * span)[None, :])[0] - target,
                    np.clip(start, inset, 1 - inset),
                    bounds=(inset, 1 - inset),
                    diff_step=0.003,
                    max_nfev=90,
                )
                error = np.linalg.norm(fit.fun)
                if error < best:
                    best, preceding = error, fit.x
                if best < tolerance:
                    break
            keep.append(best < tolerance)
        return np.asarray(keep, dtype=bool)


def paths(anchor, config):
    rgb = np.array(anchor["ap1_ratios"])
    rgb *= anchor["Y"] / (rgb @ AP1_Y)
    neutral = np.full(3, anchor["Y"])
    delta = rgb - neutral
    yield neutral + np.linspace(0, 1, config["colour_steps"])[:, None] * delta, 0

    color = neutral + anchor.get("exposure_chroma_fraction", 1) * delta
    center_ev = anchor.get("center_ev", 0)
    ev = np.linspace(center_ev - 1, center_ev + 1, config["exposure_steps"])
    yield color * 2 ** ev[:, None], len(ev) // 2


def target(paper, x):
    n = gray(x @ AP1_Y)
    baseline = paper.render(n, IDENTITY)
    paper_ab = (paper.render(x, IDENTITY) - baseline)[:, 1:]
    delta = paper.reference(x) - paper.reference(n)
    paper_c = np.linalg.norm(paper_ab, axis=1, keepdims=True)
    ref_c = np.linalg.norm(delta[:, 1:], axis=1, keepdims=True)
    # A zero paper departure has no hue; fall back to the reference direction.
    direction = np.divide(paper_ab, paper_c, where=paper_c > 1e-8, out=np.zeros_like(paper_ab))
    delta[:, 1:] = np.where(paper_c > 1e-8, ref_c * direction, delta[:, 1:])
    return baseline + delta, ref_c[:, 0]


def contiguous_segment(keep, center):
    if not keep[center]:
        return slice(0, 0)

    lo = hi = center
    while lo > 0 and keep[lo - 1]:
        lo -= 1
    while hi + 1 < len(keep) and keep[hi + 1]:
        hi += 1
    # The grey endpoint of a colour path is invariant and doesn't count toward its score.
    return slice(max(lo, 1) if center == 0 else lo, hi + 1)


def make_suite(config, papers, split, media, *, max_chroma_per_lightness=None):
    suite, counts = {}, {}
    for family, anchors in config[f"{split}_anchors"].items():
        samples, coverage = [], []
        for key in media:
            paper = papers[key]
            for anchor in anchors:
                for path, center in paths(anchor, config):
                    aim, chroma = target(paper, path)
                    keep = paper.reachable(
                        aim, config["density_inset"], config["reachable_delta_e76"]
                    )
                    if max_chroma_per_lightness is not None:
                        keep &= chroma <= max_chroma_per_lightness * aim[:, 0]
                    segment = contiguous_segment(keep, center)
                    retained = path[segment]
                    coverage.append(len(retained))
                    if len(retained):
                        samples.append((paper, retained, aim[segment]))
        if not samples:
            raise ValueError(f"empty {split} family: {family}")
        suite[family] = samples
        counts[family] = coverage
    return suite, counts


def errors(a, cases):
    return np.mean([np.mean((p.render(x, a) - aim) ** 2, axis=0) for p, x, aim in cases], axis=0)


def calibrate(config, parameters):
    display = Display(config["reference"])
    driver = Driver(parameters)
    catalog = json.loads(zlib.decompress((ASSETS / "catalog.json.z").read_bytes()))
    papers = {p["id"]: Paper(p, catalog["scanner_size"], display, driver) for p in catalog["paper"]}

    start = encode(np.array([0.0]))[0]
    ref = config["reference"]
    grid = np.linspace(start, ref["contrast_max_acescct"], ref["contrast_samples"])
    codes = np.linspace(start, encode(np.array([1024.0]))[0], 65537)
    levels = display.lab(decode(gray(codes)))[:, 0]
    if np.min(np.diff(levels)) < -1e-3:
        raise ValueError("nonmonotone reference display neutral ramp")
    y, index = np.unique(np.maximum.accumulate(levels), return_index=True)
    neutral_match = {key: p.reference_curve(grid, (y, codes[index])) for key, p in papers.items()}

    fitting, counts = make_suite(
        config,
        papers,
        "fitting",
        config["fitting_media"],
        max_chroma_per_lightness=config["fitting_max_chroma_per_lightness"],
    )
    weights = np.array([config["lightness_residual_weight"] ** 2, 1, 1])

    def objective(q):
        return np.mean([errors(matrix(q), cases) @ weights for cases in fitting.values()])

    rng = np.random.default_rng(76)
    seeds = [IDENTITY] + [IDENTITY + rng.normal(0, 0.12, (3, 3)) for _ in range(4)]
    results = [
        minimize(
            objective,
            start[OFF_DIAGONAL],
            method="SLSQP",
            options={"eps": 1e-4, "ftol": 1e-7, "maxiter": 160},
        )
        for start in seeds
    ]
    converged = [r for r in results if r.success and np.isfinite(r.fun)]
    if not converged:
        raise ValueError("no converged exposure-matrix fit")
    best = min(converged, key=lambda r: r.fun)
    fitted = matrix(best.x)
    holdout, holdout_counts = make_suite(config, papers, "holdout", config["holdout_media"])

    def report(suite, coverage):
        rows = {}
        score = []
        for family, cases in suite.items():
            lightness, red_green, yellow_blue = errors(fitted, cases)
            opponent = red_green + yellow_blue
            weighted = lightness * weights[0] + opponent
            score.append(weighted)
            rows[family] = {
                "L_rms": float(np.sqrt(lightness)),
                "opponent_rms": float(np.sqrt(opponent)),
                "weighted_rms": float(np.sqrt(weighted)),
                "points_per_path": coverage[family],
            }
        return {"weighted_rms": float(np.sqrt(np.mean(score))), "families": rows}

    candidate = {**parameters, "off_diagonal": best.x.reshape(3, 2).tolist()}
    measured = {
        "fitting": report(fitting, counts),
        "holdout": report(holdout, holdout_counts),
        "solver_results": [
            {"converged": bool(r.success), "loss": float(r.fun) if np.isfinite(r.fun) else None}
            for r in results
        ],
        "neutral_match_max_delta_L": neutral_match,
    }
    inputs = [BENCHMARK, TOE, ASSETS / "catalog.json.z", REQUIREMENTS, Path(__file__).resolve()]
    inputs.extend(p.scanner_file for p in papers.values())
    measured["input_sha256"] = {
        p.relative_to(ROOT).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest() for p in inputs
    }
    return candidate, measured


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--output", type=Path, help="fresh candidate directory inside .cache/")
    action.add_argument(
        "--check", action="store_true", help="compare the fit with the checked-in matrix"
    )
    args = parser.parse_args()
    output = args.output.resolve() if args.output else None
    if output and (output.exists() or not output.is_relative_to((ROOT / ".cache").resolve())):
        parser.error("choose a fresh output directory under .cache/")
    config = read(BENCHMARK)
    versions = {
        "numpy": np.__version__,
        "opencolorio": ocio.GetVersion(),
        "scipy": scipy.__version__,
    }
    if versions != dict(line.split("==") for line in REQUIREMENTS.read_text().splitlines()):
        parser.error("use the versions pinned in direct-paper-requirements.txt")
    if config["reference"]["ocio_version"] != versions["opencolorio"]:
        parser.error("benchmark display reference does not match installed OCIO")
    current = read(PARAMETERS)
    candidate, report = calibrate(config, current)
    report["environment"] = {"python": sys.version.split()[0], **versions}
    maximum = np.max(abs(np.asarray(current["off_diagonal"]) - candidate["off_diagonal"]))
    for name in ("fitting", "holdout"):
        print(f"{name}: weighted RMS {report[name]['weighted_rms']:.6f}")
    print(f"maximum coefficient change: {maximum:.8g}")
    if args.check:
        if maximum > 0.0005:
            raise SystemExit("fit differs from the recorded exposure matrix")
    else:
        output.mkdir(parents=True)
        (output / PARAMETERS.name).write_text(
            json.dumps(candidate, indent=2, allow_nan=False) + "\n", encoding="utf-8"
        )
        (output / "fit-report.json").write_text(
            json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8"
        )


if __name__ == "__main__":
    main()
