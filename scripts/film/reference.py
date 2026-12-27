"""Calibrate a shared spectral negative for positive-input printing.

Donor profiles and S4 authoring: see assets/spektrafilm for Andrea Volpato's
spektrafilm, GPLv3 code, CC BY-SA 4.0 data, modifications and the APD notice.
Only the fitted optical model and its coefficients are application inputs.
"""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import zlib

import numpy as np

from .basis import STOCKS
from .calibrate import APD_SHA256, read_apd
from .fit import WAVELENGTH, normalize, printing_observer
from .materials import ROOT, producer_hashes, read, write_material
from .printing import neutral_density

VISIBLE = (WAVELENGTH >= 400) & (WAVELENGTH <= 700)


def pool(directory, observe):
    """Average optical densities after expressing each donor in balanced units."""
    catalog = json.loads(zlib.decompress((directory / "catalog.json.z").read_bytes()))
    films = {f["id"]: f for f in catalog["negative"]}
    # Identify the donor inputs, not the catalogue revision: the latter
    # includes the paper calibrations that this fit itself feeds.
    donors = {}
    count = np.zeros(len(WAVELENGTH))
    grey = np.zeros_like(count)
    directions = np.zeros((len(count), 3))
    for name in STOCKS:
        film = films[name]
        data = zlib.decompress((directory / film["exposure_file"]).read_bytes())
        digest = sha256(json.dumps(film, sort_keys=True).encode())
        digest.update(data)
        donors[name] = digest.hexdigest()
        n = catalog["spectra_size"]
        table = np.frombuffer(data, "<f4").reshape(n, n, 3)
        base = np.asarray(film["base"])
        support = np.asarray(film["support"])
        middle = neutral_density(film, table, 1)
        bright = neutral_density(film, table, 4)
        dyes = np.asarray(film["dyes"])

        # Read the +2 EV net density to obtain the relative record gains.
        net = observe(base, (bright - base)[:, None], support)
        gain = normalize(net.density(np.ones(1)), 1)
        at_grey = observe(middle, dyes, support)
        jacobian = at_grey.weights.T @ at_grey.dyes
        step = np.linalg.solve(jacobian, np.diag(gain))
        directions[support] += dyes[support] @ step
        grey[support] += middle[support]
        count[support] += 1

    if not np.all(count[VISIBLE] > 0):
        raise ValueError("missing reference-negative coverage in 400–700 nm")
    grey[VISIBLE] /= count[VISIBLE]
    directions[VISIBLE] /= count[VISIBLE, None]
    return grey, directions, donors


def solve(meter, offsets):
    """Match APD changes from grey with signed steps in the pooled spectrum."""
    jacobian = meter.weights.T @ meter.dyes
    # Keep the chromatic differential, but make a common OD step read equally
    # in all three meter channels. The spectrum itself need not be flat.
    mapping = jacobian + (1 - jacobian.sum(axis=1, keepdims=True)) / 3
    target = offsets @ mapping.T
    steps = target @ np.linalg.inv(jacobian).T
    for _ in range(10):
        transmission = 10 ** (-steps @ meter.dyes.T)
        flux = transmission @ meter.weights
        error = -np.log10(flux) - target
        if np.max(np.abs(error)) < 1e-12:
            return steps
        derivative = np.stack(
            [(transmission @ (meter.weights * column[:, None])) / flux for column in meter.dyes.T],
            axis=2,
        )
        steps -= np.linalg.solve(derivative, error[..., None])[..., 0]
    raise ValueError("reference-negative fit did not converge")


def generate(formation, grid, output, observe):
    grey, directions, donors = pool(formation, observe)
    meter = observe(grey, directions, VISIBLE)
    description = read(grid / "grid.json")
    count = description["size"] ** 3
    offsets = np.fromfile(grid / "offsets.f64", "<f8").reshape(count, 3)
    coefficients = np.empty((count, 3), "<f4")
    for start in range(0, count, 8192):
        chunk = slice(start, start + 8192)
        coefficients[chunk] = solve(meter, offsets[chunk])
        density = grey[VISIBLE] + coefficients[chunk] @ directions[VISIBLE].T
        if not (np.isfinite(density) & (density >= 0)).all():
            raise ValueError("invalid optical density in stored reference negative")

    payload = zlib.compress(coefficients.tobytes(), 9)
    model = {
        "grid": description,
        "grey": grey[VISIBLE].tolist(),
        "directions": directions[VISIBLE].tolist(),
        "origin": {
            "donor_sha256": donors,
            "producers": producer_hashes("reference.py", "fit.py", "printing.py", "spectra.py"),
            "apd_sha256": APD_SHA256,
            "coefficients_sha256": sha256(payload).hexdigest(),
        },
    }
    output.mkdir(parents=True, exist_ok=False)
    (output / "coefficients.f32.z").write_bytes(payload)
    write_material(output / "model.json", model)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--formation", type=Path, default=ROOT / "assets/formation")
    parser.add_argument("--grid", type=Path, required=True)
    parser.add_argument("--apd", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    apd = read_apd(args.apd)
    with np.errstate(divide="raise", invalid="raise", over="raise"):
        generate(args.formation, args.grid, args.output, lambda *x: printing_observer(apd, *x))


if __name__ == "__main__":
    main()
