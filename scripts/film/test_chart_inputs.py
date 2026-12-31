"""Analytic chart preparation checks independent of the external measurements."""

from importlib.util import find_spec
import unittest


@unittest.skipUnless(
    find_spec("numpy") and find_spec("colour") and find_spec("scipy"),
    "requires the film dependencies",
)
class ChartInputs(unittest.TestCase):
    def test_seed_matches_provenance_and_has_density_first(self):
        from .chart_inputs import seed

        # The digest also distinguishes columns in the original Rust from rows here.
        self.assertEqual(seed().shape, (2, 3, 3))

    def test_stock_exclusion_removes_every_series_before_refinement(self):
        from unittest.mock import patch
        from . import charts
        from .benchmarks.basis import solutions

        series = {("gold", "a"): 1, ("gold", "b"): 2, ("portra", "c"): 4}
        with patch.object(charts, "refine", side_effect=lambda _, cases: sum(v for _, v in cases)):
            results = dict(solutions(series))
        self.assertEqual(results["gold"]["refined"], 7)
        self.assertEqual(results["gold"]["excluded"], 4)
        self.assertEqual(results["portra"]["excluded"], 3)

    def test_colour_error_uses_vector_length_not_average_component(self):
        import numpy as np
        from .benchmarks.basis import rms

        self.assertEqual(rms(np.array([[3, 4, -2], [4, -3, 2]])), ["5.00000", "2.00000"])
        self.assertEqual(rms(np.empty((0, 3))), ["", ""])

    def test_camera_projection_interpolates_in_reciprocal_temperature(self):
        import numpy as np
        from .chart_inputs import predict

        # A non-symmetric feature picks out the second entry in row order.
        features = np.array([[0, 1, 0], [0, 0, 1], [1, 0, 0]])
        coefficients = np.zeros((10, 6, 3))
        coefficients[0, 1:3] = 1
        coefficients[2, 1] = [1, 2, 3]
        coefficients[2, 2] = [7, 8, 9]
        midpoint = 2 / (1 / 4070 + 1 / 5600)
        np.testing.assert_allclose(predict(coefficients, features, midpoint), [5, 6, 7])

    def test_scanner_inverse_recovers_mixed_terms_and_channel_order(self):
        import numpy as np
        from .chart_inputs import net_apd

        # y = (g + .2 rb, b + .1 g², r + .3 gb) in sensor-channel order.
        model = np.zeros((9, 3))
        model[:3] = np.eye(3)[[2, 0, 1]]
        model[8, 0], model[4, 1], model[7, 2] = 0.2, 0.1, 0.3
        measured = np.array([[[0.45, 0.516, 0.56], [0, 0, 0]]])
        np.testing.assert_allclose(
            net_apd(measured, model), [[[0.5, 0.4, 0.5], [0, 0, 0]]], rtol=0, atol=1e-9
        )

    def test_screening_uses_legacy_contrast_and_chromatic_bend(self):
        import numpy as np
        from .chart_inputs import legacy_inverse

        # Identity forward response scales readings by .6/.5. A common-mode
        # bend adds (R-G)² to each channel with zero chromatic Hessian.
        bend = np.zeros((3, 3))
        bend[:, 0] = 1
        measured = np.array([[0.5, 0.25, 0.75], [0.5, 0.5, 0.5]])
        actual = legacy_inverse(measured, [np.eye(3), bend])
        np.testing.assert_allclose(actual, [[0.69, 0.39, 0.99], [0.6, 0.6, 0.6]])

    def test_per_frame_slope_fit_ignores_dark_grey_and_chromatic_patch(self):
        import numpy as np
        from .chart_inputs import balance

        # Two one-decade ramps with unequal slopes, both geometric mean .4.
        density = np.array(
            [
                [[0, 0, 0], [0.3, 0.3, 0.3], [0, 1, 1], [0.5, 0.7, 1.1]],
                [[0, 0, 0], [0.1, 0.2, 0.3], [1, 0, 1], [0.9, 0.6, 0.5]],
            ]
        )
        result = balance(density, np.array([0.01, 0.08, 0.6, 0.8]), np.array([1, 1, 0, 1], bool))
        np.testing.assert_allclose(result[:, 3] - result[:, 1], 0.4)
        np.testing.assert_allclose(result[:, 1], [[0.6, 0.3, 0.15], [0.05, 0.2, 0.6]])

    def test_grey_trajectory_is_sorted_and_interpolated_in_log_light(self):
        import numpy as np
        from .chart_inputs import trajectory

        bins, interpolation, supported = trajectory(
            np.array([0.4, 0.2, 0.1, 0.05]), np.array([True, False, True, False])
        )
        np.testing.assert_array_equal(bins, [[0, 0, 1, 0], [1, 0, 0, 0]])
        np.testing.assert_allclose(interpolation[1], [0.5, 0.5])
        np.testing.assert_array_equal(supported, [True, True, True, False])
