#!/usr/bin/env python3
"""Export spektrafilm's nonspatial functions/data for the native application.

Run in the pinned upstream environment. Upstream is a generation dependency only.
No photograph inputs or runtime Python are involved.
"""

from pathlib import Path
import argparse
import dataclasses
import hashlib
import importlib
import json
import os
import subprocess
import sys
import tempfile
import zlib

from build import LOCK, REVISION, verify_environment
from characteristic import PARAMETERS
from source_materials import load_materials, trace_files

ROOT = Path(__file__).resolve().parents[2]


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--scanner-size", type=int, default=65, choices=[17, 33, 65])
    args = parser.parse_args()
    cache = ROOT / ".cache"
    cache.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="spektrafilm-export-", dir=cache) as temporary:
        export(args, Path(temporary))


def export(args, scratch):
    dependencies = verify_environment()
    upstream = args.upstream.resolve()
    output = args.output.resolve()
    actual = subprocess.check_output(
        ["git", "-C", str(upstream), "rev-parse", "HEAD"], text=True
    ).strip()
    if actual != REVISION:
        raise ValueError("review a new upstream pin before regenerating")
    status = subprocess.check_output(
        ["git", "-C", str(upstream), "status", "--porcelain"], text=True
    ).strip()
    if status:
        raise ValueError("use an unchanged upstream checkout")
    if output.exists() or not output.is_relative_to((ROOT / ".cache").resolve()):
        raise ValueError("choose a fresh output directory under checkout .cache/")
    os.environ["NUMBA_CACHE_DIR"] = str(scratch / "numba")
    os.environ["MPLCONFIGDIR"] = str(scratch / "matplotlib")
    for key in [
        "NUMBA_NUM_THREADS",
        "OPENBLAS_NUM_THREADS",
        "OMP_NUM_THREADS",
        "VECLIB_MAXIMUM_THREADS",
    ]:
        os.environ[key] = "4"
    sys.dont_write_bytecode = True
    sys.path.insert(0, str(upstream / "src"))
    np = importlib.import_module("numpy")
    colour = importlib.import_module("colour")
    optimize = importlib.import_module("scipy.optimize")
    api = importlib.import_module("spektrafilm.runtime.api")
    Pipeline = importlib.import_module("spektrafilm.runtime.pipeline").SimulationPipeline
    spectral = importlib.import_module("spektrafilm.utils.spectral_upsampling")
    gamut = importlib.import_module("spektrafilm.utils.gamut_compression")
    couplers = importlib.import_module("spektrafilm.model.couplers")
    develop_simple = importlib.import_module("spektrafilm.model.develop").develop_simple
    density_to_light = importlib.import_module("spektrafilm.utils.conversions").density_to_light
    color_enlarger = importlib.import_module("spektrafilm.model.color_filters").color_enlarger
    standard_illuminant = importlib.import_module(
        "spektrafilm.model.illuminants"
    ).standard_illuminant
    output.mkdir(parents=True)
    reference = json.loads((ROOT / "assets/ocio/authoring-reference.json").read_text())[
        "reference"
    ]["parameters"]
    prefix = Path(os.environ.get("OCIO_PREFIX", ROOT / ".cache/deps/ocio-install")).resolve()
    helper = scratch / "reference"
    subprocess.run(
        [
            os.environ.get("CXX", "/usr/bin/clang++"),
            "-std=c++17",
            "-O3",
            "-Wall",
            "-Wextra",
            "-Werror",
            "-I" + str(prefix / "include"),
            str(ROOT / "scripts/spektrafilm/reference.cpp"),
            "-L" + str(prefix / "lib"),
            "-Wl,-rpath," + str(prefix / "lib"),
            "-lOpenColorIO",
            "-o",
            str(helper),
        ],
        check=True,
    )

    def ocio(values, direction):
        a = np.asarray(values, dtype="<f4").reshape(-1, 3)
        source = scratch / "input.f32"
        dest = scratch / "output.f32"
        a.tofile(source)
        subprocess.run(
            [
                str(helper),
                direction,
                str(source),
                str(dest),
                *[format(v, ".17g") for v in reference],
            ],
            check=True,
        )
        out = np.fromfile(dest, dtype="<f4").reshape(-1, 3)
        assert np.isfinite(out).all() and out.shape == a.shape
        return out.astype(float)

    def cct(v):
        return np.where(
            v <= 0.0078125,
            10.5402377416545 * v + 0.0729055341958355,
            (np.log2(np.maximum(v, 1e-300)) + 9.72) / 17.52,
        )

    refprim = np.array(reference[1:7]).reshape(3, 2)
    white = np.array(reference[7:9])
    reference_xyz = colour.normalised_primary_matrix(refprim, white)

    reference_space = "Antitone_p3rec50"
    colour.RGB_COLOURSPACES[reference_space] = colour.RGB_Colourspace(
        reference_space, refprim, white, whitepoint_name="D65"
    )

    gray_target = ocio([[PARAMETERS["gray"]] * 3], "forward")[0]
    finishing = gamut.OutputGamutCompressSpec(
        algorithm="cam16ucs", knee=(0.0, 1.0, 6.0), lightness_compression=None
    )

    local_materials, local_validation = load_materials()

    def params(film, paper):
        p = api.init_params(
            "kodak_portra_400" if film in local_materials else film,
            "kodak_portra_endura" if paper in local_materials else paper,
        )
        if film in local_materials:
            p.film = local_materials[film]
            p.settings.apply_hanatos2025_adaptation_window = False
        if paper in local_materials:
            p.print = local_materials[paper]
        if film in local_materials or paper in local_materials:
            p.settings.neutral_print_filters_from_database = False
        p.io.input_color_space = "ACEScg"
        p.io.input_cctf_decoding = False
        p.io.output_color_space = reference_space
        p.io.output_cctf_encoding = False
        p.io.output_gamut_compress = finishing
        p.debug.lut_mode = True
        return api.digest_params(p)

    def print_density(p, pipeline, exposure):
        if p.print.info.stock in local_materials:
            # Use the sampled reconstruction, not upstream's print-curve morph.
            d = p.print.data
            return develop_simple(exposure, d.log_exposure, d.density_curves)
        return pipeline._printing_stage.develop(exposure)

    paths = sorted((upstream / "src/spektrafilm/data/profiles").glob("*.json"))
    infos = {p.stem: json.loads(p.read_text())["info"] for p in paths}
    for id, profile in local_materials.items():
        if id in infos:
            raise ValueError(f"local material shadows a pinned profile: {id}")
        infos[id] = dataclasses.asdict(profile.info)
    infos = dict(sorted(infos.items()))
    negative_ids = [
        k for k, v in infos.items() if v["stage"] == "filming" and v["type"] == "negative"
    ]
    paper_ids = [k for k, v in infos.items() if v["stage"] == "printing"]
    spectra = spectral.HANATOS2025_SPECTRA_LUT.astype("<f2")
    assert spectra.shape[0] == spectra.shape[1] and spectra.shape[2] == 81
    n = len(spectra)
    (output / "irradiance_xy_tc.f16.z").write_bytes(zlib.compress(spectra.tobytes(), 9))
    values = np.linspace(0, 1, n)
    tc_cells = np.stack(np.meshgrid(values, values, indexing="ij"), axis=-1)
    catalog = {
        "schema": 2,
        "revision": REVISION,
        "spectra_size": n,
        "wavelengths": 81,
        "scanner_size": args.scanner_size,
        "negative": [],
        "paper": [],
        "pairs": [],
        "remap": {},
        "authoring_reference": reference,
        "print_gray_Y": 0.1,
        "source_profile_sha256": {p.name: sha(p) for p in paths},
    }
    for name in negative_ids:
        p = params(name, "kodak_portra_endura")
        d = p.film.data
        curve = d.density_curves - np.nanmin(d.density_curves, axis=0)
        M = (
            couplers.compute_dir_couplers_matrix(p.film_render.dir_couplers)
            * p.film_render.dir_couplers.amount
            if p.film_render.dir_couplers.active
            else np.zeros((3, 3))
        )
        pre = (
            couplers.compute_density_curves_before_dir_couplers(curve, d.log_exposure, M)
            if p.film_render.dir_couplers.active
            else curve
        )
        sensitivity = np.nan_to_num(10**d.log_sensitivity)
        effective = sensitivity
        if p.settings.apply_hanatos2025_adaptation_window:
            window = spectral.eval_spectral_bandpass_window(d.hanatos2025_adaptation_window_params)
            light = standard_illuminant(p.film.info.reference_illuminant)
            normalization = np.sum(sensitivity * light[:, None] * window, axis=0) / np.sum(
                sensitivity * light[:, None], axis=0
            )
            effective = sensitivity * window / normalization
        xy = spectral._illuminant_to_xy(p.film.info.reference_illuminant)
        matrix = colour.RGB_to_XYZ(
            np.eye(3),
            "ACEScg",
            illuminant=xy,
            chromatic_adaptation_transform="CAT16",
            apply_cctf_decoding=False,
        ).T
        illuminant = p.film.info.reference_illuminant
        if illuminant not in catalog["remap"]:
            compressed = gamut.compress_xy(
                spectral._quad2tri(tc_cells).reshape(-1, 2), xy, p.io.input_gamut_compress
            ).reshape(n, n, 2)
            coords = spectral._tri2quad(compressed).astype("<f8")
            file = f"input_gamut_{illuminant}.f64.z"
            (output / file).write_bytes(zlib.compress(coords.tobytes(), 9))
            catalog["remap"][illuminant] = file
        valid = np.isfinite(d.base_density) & np.isfinite(d.channel_density).all(axis=1)
        catalog["negative"].append(
            {
                "id": name,
                "name": p.film.info.name,
                "illuminant": illuminant,
                "matrix": matrix.tolist(),
                "sensitivity": effective.tolist(),
                "log_exposure": d.log_exposure.tolist(),
                "density_curves": curve.tolist(),
                "pre_DIR_curves": pre.tolist(),
                "DIR_matrix": M.tolist(),
                "gamma": np.broadcast_to(p.film_render.density_curve_gamma, (3,)).tolist(),
                "dyes": np.nan_to_num(d.channel_density).tolist(),
                "base": np.nan_to_num(d.base_density).tolist(),
                "support": valid.tolist(),
            }
        )
    probes = np.array(
        [
            [0.18, 0.18, 0.18],
            [0.18, 0.02, 0.01],
            [0.02, 0.18, 0.01],
            [0.01, 0.02, 0.18],
            [0.32, 0.16, 0.10],
            [-0.01, 0.12, 0.3],
            [2.0, 2.0, 2.0],
            [0.0, 0.0, 0.0],
        ]
    )
    fixtures = {"revision": REVISION, "cases": []}
    output_validation = {}
    local_pairs = {}
    for name in paper_ids:
        p = params("kodak_portra_400", name)
        pipe = Pipeline(p)
        stage = pipe._printing_stage
        scanner = pipe._scanning_stage
        axis = np.asarray(p.print.data.log_exposure)
        curves = print_density(p, pipe, np.repeat(axis[:, None], 3, axis=1).reshape(1, -1, 3))
        curves = curves.reshape(-1, 3)

        def read_h(h):
            density = print_density(p, pipe, np.array(h).reshape(1, -1, 3))
            return scanner.scan(density).reshape(-1, 3)

        initial = stage.expose(
            pipe._filming_stage.develop(pipe._filming_stage.expose(np.full((1, 1, 3), 0.18)))
        ).reshape(3)
        result = optimize.least_squares(
            lambda h: read_h(h)[0] - gray_target,
            initial,
            bounds=(float(axis.min()), float(axis.max())),
            xtol=1e-13,
            ftol=1e-13,
            gtol=1e-13,
        )
        assert result.success and np.max(abs(read_h(result.x)[0] - gray_target)) < 1e-9, (
            name,
            result.message,
        )
        nscan = args.scanner_size
        lo = curves.min(axis=0)
        hi = curves.max(axis=0)
        axes = [np.linspace(a, b, nscan) for a, b in zip(lo, hi)]
        density = np.stack(np.meshgrid(*axes, indexing="ij"), axis=-1).reshape(-1, 3)
        rgb = np.concatenate(
            [
                scanner.scan(v.reshape(1, -1, 3)).reshape(-1, 3)
                for v in np.array_split(density, max(1, len(density) // 8192))
            ]
        )
        carrier = ocio(rgb, "inverse")
        assert (rgb >= 0).all() and (rgb <= 1).all()
        assert (carrier >= 0).all() and (carrier <= 1024).all()
        roundtrip = float(np.max(abs(ocio(carrier, "forward") - rgb)))
        assert roundtrip < 0.00005
        output_validation[name] = {"nodes": len(rgb), "max_reference_roundtrip": roundtrip}
        encoded = cct(carrier)
        filename = f"{name}-scan.cct.z"
        (output / filename).write_bytes(zlib.compress(encoded.astype("<f4").tobytes(), 9))
        catalog["paper"].append(
            {
                "id": name,
                "name": p.print.info.name,
                "log_exposure": axis.tolist(),
                "density_curves": curves.tolist(),
                "scanner_min": lo.tolist(),
                "scanner_max": hi.tolist(),
                "scanner_file": filename,
                "positive_gray_logH": result.x.tolist(),
            }
        )
        for film in negative_ids:
            p = params(film, name)
            pipe = Pipeline(p)
            filming = pipe._filming_stage
            stage = pipe._printing_stage
            scanner = pipe._scanning_stage
            neutral = filming.develop(filming.expose(np.full((1, 1, 3), 0.18)))
            local_pair = film in local_materials or name in local_materials
            if local_pair:
                d = p.film.data
                dye_density = d.base_density + d.channel_density @ neutral.reshape(3)
                cc = balance_print(
                    np.nan_to_num(10**p.print.data.log_sensitivity),
                    standard_illuminant(p.enlarger.illuminant),
                    density_to_light(dye_density, 1.0),
                    result.x,
                    color_enlarger,
                )
                (
                    p.enlarger.c_filter_neutral,
                    p.enlarger.m_filter_neutral,
                    p.enlarger.y_filter_neutral,
                ) = cc
                pipe.soft_update(
                    c_filter_neutral=cc[0], m_filter_neutral=cc[1], y_filter_neutral=cc[2]
                )
            pre_h = stage._film_cmy_to_print_log_raw(neutral)
            aim_y = float(gray_target @ reference_xyz[1]) if local_pair else 0.1

            def gray_at(logtime):
                h = np.log10(10**pre_h * 10**logtime + 1e-10)
                out = scanner.scan(print_density(p, pipe, h)).reshape(3)
                return float(out @ reference_xyz[1]) - aim_y

            logtime = optimize.brentq(gray_at, -4, 4, xtol=1e-13)
            if local_pair:
                local_pairs[f"{film}/{name}"] = {"filter_cc": cc.tolist(), "log_time": logtime}
            p.enlarger.print_exposure = 10**logtime
            pipe = Pipeline(p)
            filming = pipe._filming_stage
            stage = pipe._printing_stage
            scanner = pipe._scanning_stage
            sensitivity = np.nan_to_num(10**p.print.data.log_sensitivity)
            source = standard_illuminant(p.enlarger.illuminant)
            lamp = stage._enlarger_service.enlarger_filtered_illuminant(source)
            factor = float(
                np.asarray(stage._compute_exposure_factor_midgray(sensitivity, lamp)).reshape(-1)[0]
            )
            preflash = stage._compute_raw_preflash(source, sensitivity).reshape(3)
            catalog["pairs"].append(
                {
                    "negative": film,
                    "paper": name,
                    "weights": (lamp[:, None] * sensitivity * factor).tolist(),
                    "preflash": preflash.tolist(),
                    "print_exposure": p.enlarger.print_exposure,
                }
            )
            h = filming.expose(probes.reshape(1, -1, 3))
            d = filming.develop(h)
            ph = stage.expose(d)
            pd = print_density(p, pipe, ph)
            out = scanner.scan(pd).reshape(-1, 3)
            if local_pair:
                np.testing.assert_allclose(
                    out[0], gray_target, atol=1e-7, rtol=0, err_msg=f"{film}/{name}"
                )
            fixtures["cases"].append(
                {
                    "negative": film,
                    "paper": name,
                    "input": probes.tolist(),
                    "film_h": h.reshape(-1, 3).tolist(),
                    "film_density": d.reshape(-1, 3).tolist(),
                    "paper_h": ph.reshape(-1, 3).tolist(),
                    "paper_density": pd.reshape(-1, 3).tolist(),
                    "reference_rgb": out.tolist(),
                }
            )
        print(name, "complete", flush=True)
    raw = json.dumps(catalog, separators=(",", ":"), allow_nan=False).encode()
    (output / "catalog.json.z").write_bytes(zlib.compress(raw, 9))
    (output / "conformance.json").write_text(
        json.dumps(fixtures, separators=(",", ":"), allow_nan=False) + "\n"
    )
    selection = {
        "revision": REVISION,
        **{
            key: [
                {
                    "id": v["id"],
                    "name": v["name"],
                    **(
                        {"source": local_materials[v["id"]].metadata.datasource}
                        if v["id"] in local_materials
                        else {}
                    ),
                }
                for v in catalog[key]
            ]
            for key in ["negative", "paper"]
        },
    }
    (output / "selection.json").write_text(json.dumps(selection, indent=2) + "\n")
    entries = [f'    ("{p.name}", include_bytes!("{p.name}")),' for p in sorted(output.glob("*.z"))]
    (output / "index.rs").write_text(
        "// Generated by scripts/spektrafilm/export.py.\npub(super) const FILES: &[(&str, &[u8])] = &[\n"
        + "\n".join(entries)
        + "\n];\n"
    )
    sources = {
        str(p.relative_to(upstream)): sha(p)
        for p in sorted((upstream / "src/spektrafilm").rglob("*.py"))
    }
    provenance = {
        "schema": 2,
        "source": "https://github.com/andreavolpato/spektrafilm",
        "author": "Andrea Volpato",
        "revision": REVISION,
        "modification": "Antitone factors the nonspatial model, uses a common wide-reference CAM16-UCS finish without separate lightness rolloff, and calibrates print time on neutral 0.18 to Y=0.1. Spektrafilm data derivatives CC BY-SA 4.0; native algorithm ports GPLv3.",
        "source_code_sha256": sources,
        "environment_lock_sha256": sha(LOCK),
        "build_tool_sha256": sha(ROOT / "scripts/spektrafilm/build.py"),
        "authoring_reference_sha256": sha(ROOT / "assets/ocio/authoring-reference.json"),
        "locked_dependencies": dependencies,
        "generation_dependencies": {
            "python": sys.version,
            "numpy": np.__version__,
            "scipy": importlib.import_module("scipy").__version__,
            "colour-science": colour.__version__,
            "OpenColorIO": "2.6.0",
        },
        "generator_sha256": sha(Path(__file__)),
        "characteristic_sha256": sha(Path(__file__).with_name("characteristic.py")),
        "characteristic_definition_sha256": sha(ROOT / "assets/looks/reference-negative.json"),
        "paper_output_validation": output_validation,
        "local_materials": {
            "producer_sha256": sha(Path(__file__).with_name("source_materials.py")),
            "source_sha256": {
                path.relative_to(ROOT).as_posix(): sha(path) for path in trace_files()
            },
            "reconstruction": local_validation,
            "pair_calibration": local_pairs,
        },
        "output_finishing": {
            "reference_parameters": reference,
            **dataclasses.asdict(finishing),
            "exposure_calibration": "Common authoring-reference gray 0.18; negative/media print time targets viewed Y=0.1 through the same finish.",
        },
        "reference_helper_sha256": sha(ROOT / "scripts/spektrafilm/reference.cpp"),
        "source_lut_sha256": sha(
            upstream / "src/spektrafilm/data/luts/spectral_upsampling/irradiance_xy_tc.npy"
        ),
        "files": {
            p.name: {"bytes": p.stat().st_size, "sha256": sha(p)} for p in sorted(output.iterdir())
        },
    }
    (output / "provenance.json").write_text(json.dumps(provenance, indent=2) + "\n")
    print("Runtime asset bytes", sum(p.stat().st_size for p in output.glob("*.z")))


def balance_print(sensitivity, illuminant, neutral_transmission, target, color_enlarger):
    """Use lamp filtration and time to hit the calibrated three-record neutral."""
    import numpy as np
    from scipy.optimize import least_squares

    def exposure(cc):
        light = color_enlarger(illuminant, cc) * neutral_transmission
        h = np.log10(light @ sensitivity)
        return h - h.mean()

    # One filter can remain open. Try each choice and keep the least filtration.
    candidates = []
    for open_channel in range(3):
        other = np.arange(3) != open_channel

        def filters(values):
            cc = np.zeros(3)
            cc[other] = values
            return cc

        fit = least_squares(
            lambda values: exposure(filters(values)) - (target - target.mean()),
            [40.0, 40.0],
            bounds=(0, 300),
            gtol=1e-13,
        )
        if fit.success and np.max(np.abs(fit.fun)) < 1e-8:
            candidates.append(filters(fit.x))
    if not candidates:
        raise ValueError("could not balance derived print pair with the shared enlarger")
    return min(candidates, key=np.sum)


if __name__ == "__main__":
    main()
