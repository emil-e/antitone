"""Broadband fit controls without external measurements or scanner profiles."""

from hashlib import sha256
from importlib.util import find_spec
import json
from pathlib import Path
import unittest


class InstalledBroadband(unittest.TestCase):
    def test_record_identifies_all_three_models(self):
        directory = Path(__file__).resolve().parents[2] / "assets/scan"
        record = json.loads((directory / "broadband-provenance.json").read_bytes())
        for name, rows in (("matrix", 10), ("icc", 10), ("generic", 1)):
            path = directory / f"broadband-{name}.f64"
            data = path.read_bytes()
            self.assertEqual(len(data), rows * 27 * 8)
            self.assertEqual(sha256(data).hexdigest(), record["output_sha256"][path.name])


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "scipy", "colour")),
    "requires the film authoring environment",
)
class Broadband(unittest.TestCase):
    def test_screen_requires_rgb_order_and_separation_on_every_stock(self):
        import numpy as np
        from .broadband_inputs import WAVELENGTH, screen

        # Three monochromatic channels, one swapped and one barely separated variant.
        peaks = np.eye(len(WAVELENGTH))[[48, 34, 15]].T
        weak = peaks @ np.array([[0.55, 0.45, 0], [0.45, 0.55, 0], [0, 0, 1]])
        sensors = np.stack([peaks, peaks[:, [0, 2, 1]], weak])
        clear = np.ones(len(WAVELENGTH))
        np.testing.assert_array_equal(screen(sensors, [(clear, peaks)]), peaks[None])
        self.assertEqual(len(screen(sensors, [(clear, peaks), (clear, weak)])), 0)

    def test_matrix_rows_map_adapted_ap1_to_clear_normalized_readings(self):
        import numpy as np
        from . import broadband as b

        day = b.illuminant("D65")
        xyz = day[:, None] * b.CMF
        xyz /= xyz[:, 1].sum()
        # A device perfectly spanned by the target observer has no fit residual.
        filters = np.array([[0.7, 0.1, 0.2], [0.1, 1, 0.3], [0.2, 0.05, 0.9]])
        sensor = b.rows(filters @ xyz.T).T
        patches = np.random.default_rng(23).uniform(size=(24, len(day)))
        matrix = b.matrix_rows(sensor[None], patches, day)[0]
        np.testing.assert_allclose(matrix.sum(1), 1)
        ap1 = patches @ xyz @ b.adapt(xyz.sum(0)).T
        np.testing.assert_allclose(ap1 @ matrix.T, patches @ sensor, atol=1e-12)

    def test_local_and_global_icc_recover_a_linear_profile_despite_channel_gains(self):
        import numpy as np
        from . import broadband as b

        slopes = np.array([[0.7, 0.15, 0.15], [0.15, 0.8, 0.05], [0.1, 0.05, 0.85]])
        sensor = b.D50_OBSERVER @ slopes.T
        sensors = np.stack([sensor, sensor * [0.7, 0.3, 1.5]])
        patches = np.random.default_rng(33).uniform(size=(64, len(sensor)))
        expected = np.stack([slopes, slopes])
        np.testing.assert_allclose(b.local_rows(sensors, b.medium("2383")), expected, atol=1e-12)
        np.testing.assert_allclose(b.global_rows(sensors, patches), expected, atol=1e-12)

    def test_packed_affine_matches_weighted_six_coordinate_regression(self):
        import numpy as np
        from .broadband import affine
        from .fit import rows

        rng = np.random.default_rng(92)
        observations = rows(rng.uniform(size=(2, 12, 3, 3)))
        targets = rng.normal(size=(12, 27))
        prior = np.repeat([0.5 / 4, 0.5 / 8], [4, 8])
        sigma = 0.055
        model = affine(observations, targets, prior, sigma)

        basis = np.array([[1, -1, 0], [1, 1, -2]]) / np.sqrt([[2], [6]])
        features = (observations @ basis.T).reshape(-1, 6)
        weights = np.sqrt(np.tile(prior, 2) / 2)[:, None]
        x = np.column_stack([np.ones(len(features)), features])
        penalty = sigma * np.eye(7)[1:]
        design = np.vstack([weights * x, penalty])
        y = np.vstack([weights * np.tile(targets, (2, 1)), np.zeros((6, 27))])
        reference = np.linalg.lstsq(design, y, rcond=None)[0]
        packed = np.column_stack([np.ones(len(x)), observations.reshape(-1, 9)])
        np.testing.assert_allclose(packed @ model, x @ reference, atol=1e-12)

    def test_generic_minimizes_centered_errors_without_an_inference_offset(self):
        import numpy as np
        from . import broadband_inputs as bi, fit
        from .broadband import generic, moments

        stock, grey = bi.catalogue()["kodak_gold_200"]
        film = fit.Film(stock, grey)
        lights = bi.illuminant("D65")[None]
        sensors = bi.responses(bi.bell, np.random.default_rng(304).uniform(size=(5, 16)), lights)
        meter = np.column_stack([fit.WAVELENGTH, sensors[0]])
        model = generic(*moments(sensors, stock, grey, meter, np.random.default_rng(5)))
        model = model.reshape(9, 3)
        np.testing.assert_array_equal(model[3:], 0)

        rng = np.random.default_rng(5)
        stops = rng.uniform(-4, 4, (384, 1)) + rng.normal(0, 0.5, (384, 3))
        amounts = fit.develop(stock, np.log10(grey * 2**stops))
        measured = film.observe(sensors, film.dyes).density(amounts)
        target = fit.printing_observer(meter, film.mask, film.dyes, film.support).density(amounts)
        x = (measured - measured.mean(1, keepdims=True)).reshape(-1, 3)
        y = np.tile(target - target.mean(0), (len(sensors), 1))
        expected = np.linalg.lstsq(x, y, rcond=None)[0]
        np.testing.assert_allclose(np.linalg.inv(model[:3]), expected, atol=1e-12)
