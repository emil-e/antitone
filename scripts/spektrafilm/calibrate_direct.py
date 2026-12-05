#!/usr/bin/env python3
"""Fit the shared direct-paper matrices to contrast-matched ACES colours."""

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
from scipy.spatial import cKDTree

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "assets/spektrafilm"
LOOKS = ROOT / "assets/looks"
BENCHMARK = LOOKS / "direct-paper-calibration.json"
PARAMETERS = LOOKS / "direct-paper.json"
TOE = LOOKS / "reference-negative.json"
REQUIREMENTS = Path(__file__).with_name("direct-paper-requirements.txt")
PROBES = ROOT / "tests/fixtures/spektrafilm/paper-bake.json"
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

    def density_to_encoded(self, density):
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
        return np.einsum(
            "nijkc,ni,nj,nk->nc", block, weights[:, 0], weights[:, 1], weights[:, 2], optimize=False
        )

    def density_to_lab(self, density):
        return self.display.lab(decode(self.density_to_encoded(density)))

    def render_encoded(self, inputs, exposure_matrix, log_exposure_matrix):
        offsets = self.driver.offsets(inputs, exposure_matrix)
        h = self.gray + offsets @ log_exposure_matrix.T
        density = np.stack(
            [np.interp(h[:, i], self.axis, self.curves[:, i]) for i in range(3)], axis=1
        )
        return self.density_to_encoded(density)

    def render(self, inputs, exposure_matrix, log_exposure_matrix=IDENTITY):
        return self.display.lab(
            decode(self.render_encoded(inputs, exposure_matrix, log_exposure_matrix))
        )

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


class Gamut:
    """Search the represented density cube in L*/C*, without choosing a hue."""

    def __init__(self, paper):
        self.paper = paper
        self.span = paper.high - paper.low
        axis = np.linspace(0, 1, 17)
        self.nodes = np.stack(np.meshgrid(axis, axis, axis, indexing="ij"), axis=-1).reshape(-1, 3)
        self.tree = cKDTree(self.lightness_chroma(self.nodes))

    def lightness_chroma(self, fraction):
        return lightness_chroma(self.paper.density_to_lab(self.paper.low + fraction * self.span))

    def reachable(self, targets, tolerance):
        preceding = None
        keep = []
        step = 0.0004 * np.eye(3)

        def jacobian(fraction):
            high = np.minimum(fraction + step, 1)
            low = np.maximum(fraction - step, 0)
            dy = self.lightness_chroma(high) - self.lightness_chroma(low)
            return (dy / (high - low).diagonal()[:, None]).T

        for target in lightness_chroma(targets):
            nearest = self.tree.query(target, k=20)[1]
            # Start from distinct neighborhoods of the density cube.
            _, distinct = np.unique(
                (self.nodes[nearest] * 5).astype(int), axis=0, return_index=True
            )
            seeds = list(self.nodes[nearest[np.sort(distinct)[:4]]])
            if preceding is not None:
                seeds.append(preceding)
            error = np.inf
            for start in seeds:
                fit = least_squares(
                    lambda x: self.lightness_chroma(x[None, :])[0] - target,
                    np.clip(start, 1e-5, 1 - 1e-5),
                    jac=jacobian,
                    bounds=(0, 1),
                    max_nfev=36,
                    ftol=3e-6,
                    gtol=3e-6,
                    xtol=3e-6,
                )
                residual = np.linalg.norm(fit.fun)
                if residual < error:
                    error, preceding = residual, fit.x
                if error < tolerance:
                    break
            keep.append(error < tolerance)
        return np.asarray(keep)


def paths(anchor, config):
    rgb = np.array(anchor["ap1_ratios"], dtype=float)
    rgb *= anchor["Y"] / (rgb @ AP1_Y)
    neutral = np.full(3, anchor["Y"])
    delta = rgb - neutral
    # The invariant neutral endpoint would dilute the colour error.
    yield neutral + np.linspace(0, 1, config["colour_steps"])[1:, None] * delta

    color = neutral + anchor.get("exposure_chroma_fraction", 1) * delta
    center_ev = anchor.get("center_ev", 0)
    ev = np.linspace(center_ev - 1, center_ev + 1, config["exposure_steps"])
    yield color * 2 ** ev[:, None]


def inputs(config, split):
    suite = {
        family: np.concatenate([path for anchor in anchors for path in paths(anchor, config)])
        for family, anchors in config[f"{split}_anchors"].items()
    }
    dark = config[f"{split}_dark"]
    # Sample the equal-Y plane, including positive-Y colours with signed AP1 channels.
    axes = np.linalg.svd(AP1_Y[None, :])[2][1:, :]
    phase = (np.arange(8) + dark["phase_offset"]) * (2 * np.pi / 8)
    directions = np.column_stack([np.cos(phase), np.sin(phase)]) @ axes
    directions /= -directions.min(axis=1, keepdims=True)
    rgb = np.asarray(
        [
            y * (1 + strength * direction)
            for y in dark["luminances"]
            for direction in directions
            for strength in dark["chroma_fractions"]
        ]
    )
    suite["dark colours"] = rgb[np.all(rgb >= decode(-0.5), axis=1)]
    return suite


def lightness_chroma(lab):
    return np.column_stack((lab[:, 0], np.linalg.norm(lab[:, 1:], axis=1)))


def eligible(paper, tolerance, inputs_by_family):
    gamut = Gamut(paper)
    result = {}
    for key, rgb in inputs_by_family.items():
        aim = paper.reference(rgb)
        keep = gamut.reachable(aim, tolerance)
        result[key] = (rgb[keep], aim[keep], len(rgb))
    return result


def make_suites(config, papers):
    samples = {split: inputs(config, split) for split in ("fitting", "holdout")}
    measured = {}
    for key, paper in papers.items():
        cases = {
            (split, family): rgb
            for split, families in samples.items()
            if key in config[f"{split}_media"]
            for family, rgb in families.items()
        }
        if cases:
            measured[key] = eligible(paper, config["reachable_delta_lc"], cases)

    suites, coverage = {}, {}
    for split, families in samples.items():
        suites[split], coverage[split] = {}, {}
        for family in families:
            cases, counts = [], {}
            for key in config[f"{split}_media"]:
                retained, aim, total = measured[key][split, family]
                counts[key] = {"eligible": len(retained), "total": total}
                if len(retained):
                    cases.append((papers[key], retained, aim))
            if not cases:
                raise ValueError(f"empty {split} family: {family}")
            suites[split][family] = cases
            coverage[split][family] = counts
    return suites, coverage


def squared_errors(rendered, target):
    lightness, chroma = lightness_chroma(rendered).T
    aim_lightness, aim_chroma = lightness_chroma(target).T
    aim_ab = target[:, 1:]
    direction = np.divide(
        aim_ab, aim_chroma[:, None], where=aim_chroma[:, None] > 1e-8, out=np.zeros_like(aim_ab)
    )
    # The hue term is the part of squared a*b* error not explained by chroma.
    hue = np.maximum(2 * aim_chroma * (chroma - (rendered[:, 1:] * direction).sum(axis=1)), 0.0)
    return np.stack([(lightness - aim_lightness) ** 2, (chroma - aim_chroma) ** 2, hue], axis=1)


def errors(a, b, cases):
    return np.mean(
        [np.mean(squared_errors(p.render(x, a, b), aim), axis=0) for p, x, aim in cases], axis=0
    )


def paper_models(config, parameters):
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

    return papers, neutral_match


def calibrate(config, parameters):
    papers, neutral_match = paper_models(config, parameters)
    suites, coverage = make_suites(config, papers)
    weights = np.asarray(config["squared_error_weights"])

    def objective(q):
        a, b = matrix(q[:6]), matrix(q[6:])
        return np.mean([errors(a, b, cases) @ weights for cases in suites["fitting"].values()])

    rng = np.random.default_rng(76)
    seeds = [np.zeros(12)] + list(rng.normal(0, 0.12, (4, 12)))
    results = [
        minimize(
            objective, start, method="SLSQP", options={"eps": 1e-4, "ftol": 1e-5, "maxiter": 160}
        )
        for start in seeds
    ]
    converged = [r for r in results if r.success and np.isfinite(r.fun)]
    if not converged:
        raise ValueError("no converged direct-paper fit")
    best = min(converged, key=lambda r: r.fun)
    a, b = matrix(best.x[:6]), matrix(best.x[6:])

    def report(suite, counts):
        by_family = {family: errors(a, b, cases) for family, cases in suite.items()}
        return {
            "weighted_rms": float(np.sqrt(np.mean(list(by_family.values()), axis=0) @ weights)),
            "families": {
                name: {"L_C_hue_rms": np.sqrt(values).tolist(), "coverage": counts[name]}
                for name, values in by_family.items()
            },
        }

    candidate = {
        **parameters,
        "exposure_off_diagonal": best.x[:6].reshape(3, 2).tolist(),
        "log_exposure_off_diagonal": best.x[6:].reshape(3, 2).tolist(),
    }
    measured = {
        **{split: report(suite, coverage[split]) for split, suite in suites.items()},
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


def baked_probes(config, parameters):
    """Independent tetrahedral sampling of the 65³ paper carrier at off-grid probes."""
    papers, _ = paper_models(config, parameters)
    rgb = np.asarray(config["bake_probes"], dtype=np.float32)
    start = -0.5
    end = start + (encode(0.18) - start) * (64 / 38)
    position = (
        np.clip(
            (encode(rgb.astype(float)).astype(np.float32) - start)
            / (np.float32(end) - np.float32(start)),
            0,
            1,
        )
        * 64
    )
    cell = np.minimum(position.astype(int), 63)
    fractions = position - cell
    axes = np.argsort(-fractions, axis=1, kind="stable")
    steps = np.cumsum(np.eye(3, dtype=int)[axes], axis=1)
    corners = np.concatenate((cell[:, None, :], cell[:, None, :] + steps), axis=1)
    samples = decode(start + corners.reshape(-1, 3) * ((end - start) / 64))
    levels = np.column_stack(
        (np.ones(len(rgb)), np.take_along_axis(fractions, axes, axis=1), np.zeros(len(rgb)))
    )
    weights = -np.diff(levels, axis=1)
    a = matrix(np.ravel(parameters["exposure_off_diagonal"]))
    b = matrix(np.ravel(parameters["log_exposure_off_diagonal"]))
    values = {}
    for key, paper in papers.items():
        carrier = paper.render_encoded(samples, a, b).astype(np.float32).reshape(-1, 4, 3)
        interpolated = np.einsum("ni,nic->nc", weights, carrier)
        values[key] = {
            "encoded_ap1": interpolated.tolist(),
            "display_p3_lab": paper.display.lab(decode(interpolated)).tolist(),
        }
    return {"linear_ap1": config["bake_probes"], "papers": values}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--output", type=Path, help="fresh candidate directory inside .cache/")
    action.add_argument(
        "--check", action="store_true", help="compare the fit with the checked-in matrices"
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
    maximum = max(
        np.max(np.abs(np.asarray(current[key]) - candidate[key]))
        for key in ("exposure_off_diagonal", "log_exposure_off_diagonal")
    )
    for name in ("fitting", "holdout"):
        print(f"{name}: weighted RMS {report[name]['weighted_rms']:.6f}")
    print(f"maximum coefficient change: {maximum:.8g}")
    if args.check:
        if maximum > 0.0005:
            raise SystemExit("fit differs from the recorded matrices")
        actual, expected = baked_probes(config, current), read(PROBES)
        np.testing.assert_array_equal(actual["linear_ap1"], expected["linear_ap1"])
        if actual["papers"].keys() != expected["papers"].keys():
            raise SystemExit("bake probes differ from the recorded paper catalogue")
        for name, paper in actual["papers"].items():
            np.testing.assert_allclose(
                paper["encoded_ap1"],
                expected["papers"][name]["encoded_ap1"],
                atol=2e-6,
                rtol=0,
                err_msg=name,
            )
            np.testing.assert_allclose(
                paper["display_p3_lab"],
                expected["papers"][name]["display_p3_lab"],
                atol=0.002,
                rtol=0,
                err_msg=name,
            )
    else:
        output.mkdir(parents=True)
        (output / PARAMETERS.name).write_text(
            json.dumps(candidate, indent=2, allow_nan=False) + "\n", encoding="utf-8"
        )
        (output / "fit-report.json").write_text(
            json.dumps(report, indent=2, allow_nan=False) + "\n", encoding="utf-8"
        )
        (output / PROBES.name).write_text(
            json.dumps(baked_probes(config, candidate), indent=2, allow_nan=False) + "\n",
            encoding="utf-8",
        )


if __name__ == "__main__":
    main()
