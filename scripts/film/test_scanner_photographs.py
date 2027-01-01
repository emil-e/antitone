"""Controls for the paired RGB study without requiring private negatives or rawpy."""

from importlib.util import find_spec
import unittest


@unittest.skipUnless(find_spec("numpy"), "requires NumPy")
class ScannerPhotographs(unittest.TestCase):
    def test_sensor_sums_and_balanced_emitter_sums_precede_flat_correction(self):
        import numpy as np
        from .benchmarks.scanner_photographs import measurements

        flat = np.array([[8, 2, 2], [4, 16, 4], [4, 4, 32]])
        exposed = np.array([[4, 1, 1], [1, 4, 2], [1, 2, 4]])
        selected, summed, mixed = measurements(exposed, flat, flat.diagonal())
        np.testing.assert_allclose(selected, [1 / 2, 1 / 4, 1 / 8])
        np.testing.assert_allclose(summed, [6 / 12, 7 / 24, 7 / 40])
        # Equal empty-gate primary flux weights the three exposures 4:2:1.
        np.testing.assert_allclose(mixed, [19 / 44, 14 / 44, 12 / 48])

    def test_rebate_sets_zero_density_and_excludes_open_gate(self):
        import numpy as np
        from .benchmarks.scanner_photographs import densities

        flat = np.ones((136, 182, 3, 3))
        exposed = flat.copy()
        with self.assertRaisesRegex(ValueError, "rebate"):
            densities(exposed, flat)
        exposed[:, 14:17] = 0.2
        exposed[50, 90] = 0.02
        # All three acquisitions see one cell a decade below clear film.
        np.testing.assert_allclose(densities(exposed, flat).sum(0), np.ones((3, 3)))

    def test_inverse_unmixes_cross_terms_and_handles_a_fold(self):
        import numpy as np
        from .benchmarks.scanner_photographs import inverse

        # [B, R, G] + 0.1 [RG, GB, BR], evaluated at [0.2, 0.3, 0.5].
        model = np.zeros((9, 3))
        model[:3] = np.eye(3)[[1, 2, 0]]
        model[6:] = 0.1 * np.eye(3)
        actual = inverse(np.array([0.506, 0.215, 0.31]), model)
        np.testing.assert_allclose(actual, [0.2, 0.3, 0.5], atol=1e-12, rtol=0)

        # R - R²/2 has a singular tangent at the linear estimate R=1.
        model = np.zeros((9, 3))
        model[:3] = np.eye(3)
        model[3, 0] = -0.5
        red, green, blue = inverse(np.array([1.0, 0.3, 0.2]), model)
        self.assertTrue(np.isfinite(red) and red > 1)
        np.testing.assert_allclose([green, blue], [0.3, 0.2])

    def test_scale_fits_exclude_the_whole_scored_frame(self):
        import numpy as np
        from .benchmarks.scanner_photographs import held_out

        prediction = np.ones((3, 2, 3))
        target = prediction * [0.5, 2, 3]
        target[0, 1] = [1, 4, 6]
        adjusted = held_out(prediction, target)
        np.testing.assert_allclose(adjusted[0], [[0.5, 2, 3], [0.5, 2, 3]])
        np.testing.assert_allclose(adjusted[1, 1], [0.625, 2.5, 3.75])
