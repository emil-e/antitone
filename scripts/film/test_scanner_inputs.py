"""Scanner study controls without external camera, chart or Academy readings."""

from importlib.util import find_spec
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest


def camera_record():
    # JSON object order need not match wavelength order.
    return {
        "header": {"license": "Apache-2.0"},
        "spectral_data": {
            "units": "relative",
            "index": {"main": ["R", "G", "B"]},
            "data": {"main": {str(nm): [nm, 0.1, 0.2] for nm in range(780, 379, -5)}},
        },
    }


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "scipy", "colour")),
    "requires the film authoring environment",
)
class ScannerInputs(unittest.TestCase):
    @unittest.skipUnless(find_spec("pymupdf"), "requires PDF extraction support")
    def test_academy_edition_checked_before_parsing(self):
        from .scanner_inputs import academy_table

        with TemporaryDirectory() as directory:
            pdf = Path(directory) / "S-2008-002.pdf"
            pdf.write_bytes(b"not the cited edition")
            with self.assertRaisesRegex(ValueError, "S-2008-002"):
                academy_table(pdf)

    def test_rawtoaces_reads_by_wavelength_and_checks_the_camera_license(self):
        import numpy as np
        from .scanner_inputs import sensitivity

        record = camera_record()
        with TemporaryDirectory() as directory:
            path = Path(directory) / "camera.json"
            path.write_text(json.dumps(record))
            values = sensitivity(path, revised=False)
            self.assertEqual(values.shape, (81, 3))
            np.testing.assert_array_equal(values[:, 0], np.arange(380, 781, 5))
            np.testing.assert_array_equal(values[0], [380, 0.1, 0.2])

            record["header"]["license"] = "CC0-1.0"
            path.write_text(json.dumps(record))
            with self.assertRaisesRegex(ValueError, "Apache-2.0"):
                sensitivity(path, revised=False)
            np.testing.assert_array_equal(sensitivity(path, revised=True), values)
            del record["header"]["license"]
            path.write_text(json.dumps(record))
            with self.assertRaisesRegex(ValueError, "license"):
                sensitivity(path, revised=True)

    def test_revised_camera_still_needs_the_study_grid_and_three_responsive_channels(self):
        from .scanner_inputs import sensitivity

        record = camera_record()
        spectral = record["spectral_data"]
        samples = spectral["data"]["main"]
        with TemporaryDirectory() as directory:
            path = Path(directory) / "camera.json"
            for invalid in (
                {nm: rgb for nm, rgb in samples.items() if nm != "400"},
                {**samples, "785": [0, 0, 0]},
                {**samples, "400": [0, 0]},
                {**samples, "400": [-1, 0, 0]},
                {**samples, "400": [0, float("inf"), 0]},
                {nm: [1, 0, 1] for nm in samples},
            ):
                spectral["data"]["main"] = invalid
                path.write_text(json.dumps(record))
                with self.assertRaises(ValueError):
                    sensitivity(path, revised=True)

            spectral["data"]["main"] = samples
            spectral["index"]["main"] = ["B", "G", "R"]
            path.write_text(json.dumps(record))
            with self.assertRaises(ValueError):
                sensitivity(path, revised=True)

    def test_matrix_features_ignore_gains_but_empty_gate_balance_preserves_them(self):
        import numpy as np
        from .scanner_inputs import D65, balanced, camera_basis

        raw = np.stack([np.eye(3), np.diag([2, 4, 1])]) * 10000
        camera = camera_basis(raw, D65)
        np.testing.assert_array_equal(camera[0], camera[1])
        css = np.ones((2, 3, 3)) * [1, 3, 0.1]
        day = np.array([4, 5, 6])
        scaled = balanced(css, raw, day)
        np.testing.assert_allclose(scaled[1], scaled[0] * [2, 4, 1])
        np.testing.assert_allclose(day @ scaled[0], D65)
        css[0, :, 0] = 0
        with self.assertRaisesRegex(ValueError, "positive D65"):
            balanced(css, raw, day)

    def test_emitter_order_and_missing_bands(self):
        import numpy as np
        from .scanner_inputs import emitters

        with TemporaryDirectory() as directory:
            path = Path(directory) / "emitters.csv"
            header = "nm,r1,g1,b1,r2,g2,b2\n"
            rows = "".join(f"{nm},1,2,3,4,5,6\n" for nm in range(400, 721, 5))
            path.write_text(header + rows)
            data = emitters(path)
            np.testing.assert_array_equal(data[:, 4], [[1, 2, 3], [4, 5, 6]])
            np.testing.assert_array_equal(data[:, [3, 69]], 0)
            for change in (rows.replace(",2,", ",0,"), rows.replace("405,", "400,")):
                path.write_text(header + change)
                with self.assertRaises(ValueError):
                    emitters(path)

    def test_tilt_recovers_known_planckian_colour_even_at_coolest_knot(self):
        import numpy as np
        from .fit import WAVELENGTH
        from .projection import standards
        from .scanner_inputs import temperature, tilt

        observer = standards()[:, 1:4]
        for kelvin in (4000, 11000):
            power = WAVELENGTH.astype(float) ** -5 / np.expm1(1.4388e7 / (WAVELENGTH * kelvin))
            tilted = power * np.exp(0.7 * (1000 / WAVELENGTH - 1000 / 560))
            self.assertGreater(abs(temperature(tilted, observer) - kelvin), 100)
            recovered = tilt(tilted, observer, kelvin)
            np.testing.assert_allclose(recovered, power / power.max(), atol=2e-6, rtol=0)

    def test_rgb_models_distinguish_camera_features_from_the_shared_viewing_matrix(self):
        import numpy as np
        from .benchmarks.scanner import rgb_models

        camera = np.stack([np.eye(3), np.eye(3)[[1, 0, 2]]])
        separated = np.zeros((10, 27))
        simultaneous = np.zeros((10, 27))
        # Select the first inverse row's G and R components respectively.
        separated[2, 0] = 1
        simultaneous[1, 0] = 1
        models = rgb_models(camera, separated, simultaneous, np.full((9, 3), 0.25))
        np.testing.assert_array_equal(models["separated"][:, 0, 0, 0], [0, 1])
        np.testing.assert_array_equal(models["simultaneous"][:, 0, 0, 0], [1, 0])
        # Expressing AP1 green in linear sRGB requires negative red.
        self.assertLess(models["separated-srgb"][0, 0, 0, 0], 0)
        np.testing.assert_array_equal(models["summed"], 0.25)

    def test_holdout_excludes_all_sibling_cameras_even_for_the_pooled_fit(self):
        import numpy as np
        from .benchmarks.scanner import held_out

        camera = np.stack([np.eye(3), np.eye(3)[[1, 0, 2]]] * 2)
        maker = np.array(["A", "A", "B", "B"])
        targets = np.ones((4, 3, 9, 3))
        targets[2:] *= 10
        targets[:, 1] *= 2
        targets[:, 2] *= np.array([3, 5, 3, 5])[:, None, None]
        models = held_out(camera, maker, targets)
        np.testing.assert_allclose(models["separated"][:, 0, 0, 0], [10, 10, 1, 1])
        np.testing.assert_allclose(models["simultaneous"][:, 0, 0, 0], [20, 20, 2, 2])
        np.testing.assert_allclose(models["summed"][:, 0, 0, 0], [40, 40, 4, 4])

    def test_clear_base_balance_compensates_the_mask_once(self):
        import numpy as np
        from .benchmarks.scanner import base_balanced

        # With equal sensitivity to three isolated bands, one passing
        # through a patch contributes one third of the balanced base flux.
        film = np.array([[1, 0.5, 0.25], [1, 0, 0]])
        net = base_balanced(film, np.ones((1, 3, 3)), np.eye(3)[None])
        np.testing.assert_allclose(net, np.log10(3))

    def test_forward_score_uses_base_relative_flux_and_cyclic_products(self):
        import numpy as np
        from .benchmarks.scanner import density, scores

        # A two-wavelength filter passes half the base flux and a quarter
        # of that filtered light. Take the log after mixing wavelengths.
        transmission = np.array([[0.5, 0.5], [0.25, 0]])
        net = density(transmission, np.ones((2, 3)))
        np.testing.assert_allclose(net, np.log10(4))
        model = np.zeros((9, 3))
        model[6:] = np.eye(3)
        truth = np.array([[0.1, 0.2, 0.4]])
        measured = np.array([[0.02, 0.08, 0.04]])
        np.testing.assert_allclose(scores(truth, measured, model), 0, atol=1e-15)
        self.assertGreater(scores(truth, measured, np.zeros_like(model))[0], 0.04)
