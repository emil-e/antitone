"""Analytic film-basis fits without the historical training bank."""

from importlib.util import find_spec
from pathlib import Path
import tempfile
import unittest


@unittest.skipUnless(
    find_spec("numpy") and find_spec("scipy"), "requires NumPy and SciPy for film fitting"
)
class FilmBasis(unittest.TestCase):
    def setUp(self):
        import numpy as np
        from .basis import MOMENTS, S4_MOMENTS

        self.reference = np.stack([np.eye(3), np.diag([2.0, 3.0, 4.0])])
        self.moments = np.empty(MOMENTS)
        self.s4 = np.empty(S4_MOMENTS)

    @staticmethod
    def gram(index, curvature, drive, blue=-1):
        import numpy as np

        # Observe one row along (1, blue). At a displacement (t, ±t) on
        # that axis the loss is 1 + 4 curvature t² - 4 drive t.
        direction = np.zeros(13)
        direction[index : index + 2] = [1, blue]
        matrix = curvature * np.outer(direction, direction)
        matrix[-1] = matrix[:, -1] = -drive * direction
        matrix[-1, -1] = 1
        return matrix

    def test_only_the_joint_shift_is_restrained_and_preference_uses_individual_s4_optima(self):
        import numpy as np
        from .basis import candidates

        self.moments[:] = self.gram(8, 2, 0.2)
        self.s4[:, :, :3] = self.gram(8, 1, 0.2)
        self.s4[:, :, 3:6] = self.gram(8, 3, 0.2)
        self.s4[:, :, 6:] = self.gram(8, 5, 0.2)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "synthetic.npz"
            np.savez(path, moments=self.moments, s4=self.s4, reference=self.reference)
            result = candidates(path)

        # The penalty on t is 10/9 t². All optima improve both families, so
        # the unconstrained stationary points solve each problem.
        def optimum(curvature):
            return 0.2 / (2 * curvature + 5 / 9)

        joint = (3 * optimum(2) + optimum(3)) / 4
        kodak = (optimum(3) + optimum(5)) / 2
        t = joint + (kodak - optimum(1)) / 3
        expected = self.reference[1].copy()
        expected[1] += [t, 0, -t]
        fitted = result["film-basis.json"]
        np.testing.assert_allclose(fitted["density"], self.reference[0], atol=1e-8)
        np.testing.assert_allclose(fitted["exposure"], expected, atol=1e-8)

    def test_a_single_hue_sector_limits_an_otherwise_improving_density_change(self):
        import numpy as np
        from .basis import fit_basis

        self.moments[:] = self.gram(4, 1, 0.4)
        self.moments[2, 5, :, 1] = self.gram(4, 1, 0)
        self.moments[2, 5, :, 2:] = self.gram(4, 1, 0.4 * 8 / 7)
        # One sector of one RGB variant permits only 4 t² <= .01.
        self.s4[:] = self.moments[:, 4:]
        density, exposure = fit_basis(self.moments, self.s4, self.reference)
        expected = self.reference[0].copy()
        expected[2] += [0.05, 0, -0.05]
        np.testing.assert_allclose(density, expected, atol=1e-8)
        np.testing.assert_allclose(exposure, self.reference[1], atol=1e-8)

    def test_metric_units_do_not_bias_the_relative_error_objective(self):
        import numpy as np
        from .basis import fit_basis

        self.moments[..., 0, :, :] = 10000 * self.gram(0, 1, 0, blue=1)
        self.moments[..., 1, :, :] = self.gram(0, 1, 0.2, blue=1)
        self.s4[:] = self.moments[:, :2]
        density, _ = fit_basis(self.moments, self.s4, self.reference)
        # Both red and blue increase. Green moves twice as far to preserve
        # neutral, tripling the penalty compared with opposite changes.
        t = 0.1 / (2 + 5 / 3)
        np.testing.assert_allclose(density[0], [1 + t, -2 * t, t], atol=1e-8)

    def test_bracket_uses_placed_colour_grey_trajectory_and_supported_pairs(self):
        import numpy as np
        from scripts.spektrafilm.characteristic import COLOUR
        from .charts import series

        # Use Y = green. The third patch starts halfway between the two
        # greys in log light. In frame two it gains one stop and changes hue.
        # An identical fourth patch has only weak evidence in that frame.
        target = np.array([[1, 1, 1], [4, 4, 4], [3, 2, 1], [3, 2, 1]])
        frames = np.stack([target, target])
        frames[1, 2:] = [2, 4, 6]
        # Synthesize a different cast and exposure in each cone space, then
        # encode through two non-symmetric record transforms.
        cones = np.array([[1, 0.1, 0], [0, 1, 0.2], [0, 0, 1]])
        gains = np.array([[0.1, 0.2, 0.15], [0.3, 0.2, 0.4]])
        positive = ((frames @ cones) * gains[:, None]) @ np.linalg.inv(cones)
        density = np.eye(3)[[1, 2, 0]]
        exposure = np.eye(3)[[2, 0, 1]] * [1, 2, 3]
        light = np.linalg.solve(exposure, positive.swapaxes(1, 2))
        records = np.vectorize(COLOUR.density)(light)
        bank = {
            "density": np.linalg.solve(density, records).swapaxes(1, 2),
            "placement": [1, 0, 0, 0],
            "target": target,
            "bins": np.eye(2, 4),
            "interpolate": [[1, 0], [0, 1], [0.5, 0.5], [0.5, 0.5]],
            "supported": [[1, 1, 1, 1], [1, 1, 1, 0]],
            "valid": np.ones((2, 4)),
        }
        errors = series(bank, "", cones, np.eye(3))
        accuracy, drift, weak = errors([density, exposure])
        np.testing.assert_allclose(accuracy[:-1], np.zeros((6, 3)), atol=1e-10)
        self.assertAlmostEqual(accuracy[-1, 2], 1)
        self.assertGreater(np.linalg.norm(accuracy[-1, :2]), 1)
        np.testing.assert_allclose(drift[:2], 0, atol=1e-10)
        np.testing.assert_allclose(drift[2], -accuracy[-1], atol=1e-10)
        np.testing.assert_allclose(weak, drift[2:, :2], atol=1e-10)

    def test_chart_fit_preserves_neutral_and_channel_differences_in_each_matrix(self):
        import numpy as np
        from .charts import refine

        def observations(target):
            def errors(pair):
                change = pair - self.reference
                residual = change[:, 0] - target
                return residual, np.empty((0, 3)), np.empty((0, 2))

            return errors

        # A stock with two series has the same influence as one with one.
        a = observations(np.array([[0.1, 0, -0.1], [0, -0.1, 0.1]]))
        b = observations(np.array([[0.1, -0.1, 0], [0.1, -0.1, 0]]))
        pair = refine(self.reference, [("one", a), ("two", b), ("two", b)])
        np.testing.assert_allclose(pair, refine(self.reference, [("one", a), ("two", b)]))
        change = pair - self.reference
        np.testing.assert_allclose(change.sum(-1), 0, atol=1e-14)
        np.testing.assert_allclose(np.diff(change, axis=1), 0, atol=1e-14)
        self.assertGreater(change[0, 0, 0], 0)
        self.assertLess(change[1, 0, 1], 0)

    def test_invalid_quadratic_or_missing_reference_error_cannot_define_a_fit(self):
        from .basis import fit_basis

        self.moments[:] = self.gram(0, 1, 0.2)
        self.s4[:] = self.moments[:, :2]
        for bank in [self.moments, self.s4]:
            bank[0, 0, 0, 0, 0, 0, 0] = -1
            with self.assertRaisesRegex(ValueError, "positive semidefinite"):
                fit_basis(self.moments, self.s4, self.reference)
            bank.fill(0)
            with self.assertRaisesRegex(ValueError, "positive reference error"):
                fit_basis(self.moments, self.s4, self.reference)
            bank[:] = self.gram(0, 1, 0.2)
