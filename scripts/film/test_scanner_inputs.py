"""Scanner study controls without external camera, chart or Academy readings."""

from importlib.util import find_spec
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest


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

    def test_interpolation_stops_at_measured_camera_support(self):
        import numpy as np
        from .scanner_inputs import rit

        with TemporaryDirectory() as directory:
            path = Path(directory) / "camera.txt"
            line = " ".join(map(str, range(1, 34)))
            path.write_text(f"Test\n{line}\n{line}\n{line}\n")
            samples = rit(path)["Test"]
            np.testing.assert_array_equal(samples[[3, 4, 5, 68, 69], 0], [0, 1, 1.5, 33, 0])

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
