"""Reconstruct local colour materials from their retained sensitometry and spectra."""

import json
from pathlib import Path


SOURCES = Path(__file__).resolve().parents[2] / "assets/spektrafilm/sources"
RECORDS = ("red", "green", "blue")
DYES = ("cyan", "magenta", "yellow")


def trace_files():
    return sorted(SOURCES.glob("*.json"))


def load_materials():
    import numpy as np
    from spektrafilm.profiles.io import (
        DensityCurvesModel,
        Profile,
        ProfileData,
        ProfileInfo,
        ProfileMetadata,
        load_profile,
    )

    status = json.loads((SOURCES / "densitometry.json").read_bytes())["statuses"]
    materials = {}
    diagnostics = {}
    for path in trace_files():
        if path.name == "densitometry.json":
            continue
        source = json.loads(path.read_bytes())
        if source["id"] != path.stem or source["kind"] not in ("negative", "print"):
            raise ValueError(f"invalid material source {path}")
        film = source["kind"] == "negative"
        illuminant = source.get("reference_illuminant", "D55")
        wavelengths = np.arange(380.0, 781.0, 5)
        figures = source["figures"]
        sensitivities = figures["sensitivity"]["samples"]
        spectral = figures["spectral_density"]["samples"]
        characteristic = figures["characteristic"]["samples"]
        dyes = interpolate_columns(wavelengths, spectral, DYES)
        products = density_weights(wavelengths, status[source["density_status"]])
        lo = min(characteristic[c][0][0] for c in RECORDS)
        hi = max(characteristic[c][-1][0] for c in RECORDS)
        h_printed = np.linspace(lo, hi, 513)
        target = interpolate_columns(h_printed, characteristic, RECORDS)
        measured, base, audit = reconstruct_density(target, spectral, wavelengths, dyes, products)
        h_origin = (
            source["camera_stop_zero_log_exposure"]
            if film
            else float(np.interp(1, measured[:, 1], h_printed))
        )
        h_measured = h_printed - h_origin
        reference = load_profile(source["curve_model_reference"])
        fit = fit_density_model(h_measured, measured, reference.data.density_curves_model, film)
        model = DensityCurvesModel(**fit)
        h = reference.data.log_exposure.copy()
        layers = cdf_layers(h, **fit)
        curves = layers.sum(axis=1)
        fitted = cdf_layers(h_measured, **fit).sum(axis=1)
        error = net_status_density(fitted, dyes, base, products) - (target - target[0])
        maximum = float(np.max(np.abs(error)))
        if maximum > 0.035:
            raise ValueError(f"fitted {path.stem} curve differs from the chart by {maximum:.4f} D")
        if np.max(curves[-1] - curves[-2]) > 0.001:
            raise ValueError(f"fitted {path.stem} curve has not settled at its endpoint")
        sensitivity = np.zeros_like(dyes)
        for channel, name in enumerate(RECORDS):
            x, y = np.asarray(sensitivities[name]).T
            sensitivity[:, channel] = 10 ** np.interp(
                wavelengths, x, y, left=-np.inf, right=-np.inf
            )
        if film:
            from spektrafilm.utils.spectral_upsampling import rgb_to_raw_hanatos2025

            # Align grey under the stock's reference light with the chart's zero camera stop.
            gray = rgb_to_raw_hanatos2025(
                np.full((1, 1, 3), 0.18), sensitivity, "ACEScg", False, illuminant
            ).reshape(3)
            sensitivity /= gray
        with np.errstate(divide="ignore"):
            log_sensitivity = np.log10(sensitivity)
        materials[path.stem] = Profile(
            metadata=ProfileMetadata(
                datasource=f"{source['publication']} ({source['process']}), {source['url']}"
            ),
            info=ProfileInfo(
                stock=path.stem,
                name=source["name"],
                type="negative",
                stage="filming" if film else "printing",
                use=source.get("use", "cine"),
                support=source.get("support", "film"),
                densitometer="status_" + source["density_status"],
                reference_illuminant=illuminant,
                viewing_illuminant=source.get("viewing_illuminant", "D50" if film else "K75P"),
            ),
            data=ProfileData(
                wavelengths=wavelengths,
                log_sensitivity=log_sensitivity,
                channel_density=dyes,
                base_density=base,
                midscale_neutral_density=(
                    interpolate_columns(wavelengths, spectral, ["neutral"]).ravel()
                    if "neutral" in spectral
                    else np.empty(0)
                ),
                log_exposure=h,
                density_curves=curves,
                density_curves_layers=layers,
                density_curves_model=model,
            ),
        )
        diagnostics[path.stem] = {
            "origin_logH": h_origin,
            **audit,
            "fitted_max_net_density_error": maximum,
            "fitted_rms_net_density_error": float(np.sqrt(np.mean(error**2))),
            "curve_model": {
                "reference": reference.info.stock,
                **{k: v.tolist() for k, v in fit.items()},
            },
        }
    return materials, diagnostics


def interpolate_columns(axis, trace, columns):
    import numpy as np
    from scipy.interpolate import PchipInterpolator

    def interpolate(points):
        x, y = np.asarray(points, dtype=float).T
        if len(x) < 2 or not (np.diff(x) > 0).all() or not np.isfinite(y).all():
            raise ValueError("trace must contain finite values at increasing coordinates")
        return PchipInterpolator(x, y)(np.clip(axis, x[0], x[-1]))

    return np.column_stack([interpolate(trace[name]) for name in columns])


def density_weights(wavelengths, status):
    import numpy as np

    def channel(name):
        entry = status[name]
        table = np.asarray(entry["samples"])
        axis = entry["start_nm"] + 10 * np.arange(len(table))
        left, right = entry["slopes"]
        log = np.interp(wavelengths, axis, table)
        log += left * np.minimum(wavelengths - axis[0], 0)
        log += right * np.maximum(wavelengths - axis[-1], 0)
        return 10 ** (log - 5)

    weights = np.array([channel(name) for name in RECORDS])
    return weights / weights.sum(axis=1, keepdims=True)


def read_density(spectra, products):
    import numpy as np

    return -np.log10(10**-spectra @ products.T)


def net_status_density(amounts, dyes, base, products):
    return read_density(base + amounts @ dyes.T, products) - read_density(base, products)


def reconstruct_density(target, spectral, wavelengths, dyes, products):
    import numpy as np
    from scipy.optimize import least_squares

    if "minimum" in spectral:
        base = interpolate_columns(wavelengths, spectral, ["minimum"]).ravel()
    else:
        result = least_squares(
            lambda amounts: read_density(dyes @ amounts, products) - target[0],
            np.full(3, 0.05),
            bounds=(0, np.inf),
            gtol=1e-13,
        )
        if not result.success:
            raise ValueError("minimum-density estimate did not converge")
        base = dyes @ result.x
    dmin = read_density(base, products)
    # Match net density separately from the independently published base sample.
    # The spectral product must integrate transmission before taking log density.
    net = target - target[0]
    result = []
    previous = np.zeros(3)
    for density in net:
        lower = np.maximum(0, previous - 1e-12)
        fit = least_squares(
            lambda amounts: net_status_density(amounts, dyes, base, products) - density,
            previous + 1e-7,
            bounds=(lower, np.inf),
            gtol=1e-13,
        )
        if not fit.success:
            raise ValueError("monotone dye amounts did not converge")
        previous = np.maximum(previous, fit.x)
        result.append(previous)
    curves = np.asarray(result)
    curves -= curves[0]
    error = net_status_density(curves, dyes, base, products) - net
    maximum = float(np.max(np.abs(error)))
    if maximum > 0.03:
        raise ValueError(f"net density does not close to published curves: {maximum:.4f} D")
    return (
        curves,
        base,
        {
            "max_net_density_error": maximum,
            "minimum_status_density": dmin.tolist(),
            "minimum_status_density_error": (dmin - target[0]).tolist(),
        },
    )


def cdf_layers(log_exposure, amplitudes, centers, sigmas):
    from scipy.special import ndtr

    # Spektrafilm samples layers as (exposure, speed layer, colour channel).
    return ndtr((log_exposure[:, None, None] - centers.T) / sigmas.T) * amplitudes.T


def fit_density_model(h, measured, reference, film):
    import numpy as np

    fields = ("amplitudes", "centers", "sigmas")
    start = [getattr(reference, f) for f in fields]
    fit = fit_negative_channel if film else fit_print_channel
    channels = [fit(h, y, *template) for y, *template in zip(measured.T, *start, strict=True)]
    return dict(zip(fields, np.asarray(channels).transpose(1, 0, 2), strict=True))


def evaluate_channel(h, amplitudes, centers, sigmas):
    from scipy.special import ndtr

    return (ndtr((h[:, None] - centers) / sigmas) * amplitudes).sum(axis=1)


def fit_negative_channel(h, measured, amplitudes, centers, sigmas):
    import numpy as np
    from scipy.optimize import least_squares

    levels = amplitudes / amplitudes.sum()
    offsets = centers - centers[1]

    def parameters(x):
        density_max, center, spacing, width = x
        return density_max * levels, center + offsets * spacing, sigmas * width

    def residual(x):
        error = evaluate_channel(h, *parameters(x)) - measured
        # Published negative curves do not constrain the last layer's saturation
        # on their own. Keep the shape near the corresponding Vision3 fit.
        return np.r_[error / np.sqrt(len(h)), 0.02 * (x[2:] - 1)]

    end = measured[-1]
    fit = least_squares(
        residual,
        [1.4 * end, centers[1], 1, 1],
        bounds=([end, -2, 0.6, 0.6], [2 * end, 2, 1.5, 1.5]),
        gtol=1e-12,
    )
    if not fit.success:
        raise ValueError(f"negative CDF fit failed: {fit.message}")
    return parameters(fit.x)


def fit_print_channel(h, measured, amplitudes, centers, sigmas):
    import numpy as np
    from scipy.optimize import least_squares

    reference_h = np.linspace(-4, 5, 1201)
    quantiles = [0.1, 0.5, 0.9]
    end = measured[-1]
    start10, start50, start90 = np.interp(quantiles, measured / end, h)
    ref = evaluate_channel(reference_h, amplitudes, centers, sigmas) / amplitudes.sum()
    ref10, ref50, ref90 = np.interp(quantiles, ref, reference_h)
    scale = (start90 - start10) / (ref90 - ref10)
    initial = np.array(
        [
            amplitudes / amplitudes.sum() * end,
            (centers - ref50) * scale + start50,
            sigmas * scale,
        ]
    )

    def residual(x):
        parameters = x.reshape(3, 3)
        error = evaluate_channel(h, *parameters) - measured
        # The chart reaches the shoulder. A weak tie to the registered control
        # resolves ambiguity between nearly interchangeable speed layers.
        return np.r_[error / np.sqrt(len(h)), 0.001 * (parameters - initial).ravel()]

    fit = least_squares(
        residual,
        initial.ravel(),
        bounds=([0] * 3 + [h[0] - 1] * 3 + [0.05] * 3, [2 * end] * 3 + [h[-1] + 1] * 3 + [2] * 3),
        gtol=1e-12,
    )
    if not fit.success:
        raise ValueError(f"print CDF fit failed: {fit.message}")
    parameters = fit.x.reshape(3, 3)
    return parameters[:, np.argsort(parameters[1])]
