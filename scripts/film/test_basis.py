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
        from .basis import MOMENTS

        self.reference = np.stack([np.eye(3), np.diag([2.0, 3.0, 4.0])])
        self.moments = np.empty(MOMENTS)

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

    def test_family_shift_uses_individual_optima_not_a_kodak_only_fit(self):
        import numpy as np
        from .basis import candidates

        self.moments[:, :, :3] = self.gram(8, 1, 0.2)
        self.moments[:, :, 3:] = self.gram(8, 4, 0.2)
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "synthetic.npz"
            np.savez(path, moments=self.moments, reference=self.reference)
            result = candidates(path)

        # The penalty on t is 10/9 t². All optima improve both families, so
        # the unconstrained stationary points solve the three problems.
        def optimum(curvature):
            return 0.2 / (2 * curvature + 5 / 9)

        t = optimum(3) + (optimum(4) - optimum(1)) / 3
        expected = self.reference[1].copy()
        expected[1] += [t, 0, -t]
        fitted, records = result["film-basis.json"], result["records-input.json"]
        np.testing.assert_allclose(fitted["density"], self.reference[0], atol=1e-8)
        np.testing.assert_allclose(fitted["exposure"], expected, atol=1e-8)
        np.testing.assert_array_equal(records["basis"], fitted["exposure"])
        np.testing.assert_allclose(records["exposure"], np.diag([0.5, 1 / 3, 0.25]))

    def test_a_single_hue_sector_limits_an_otherwise_improving_density_change(self):
        import numpy as np
        from .basis import fit_basis

        self.moments[:] = self.gram(4, 1, 0.4)
        self.moments[2, 5, :, 1] = self.gram(4, 1, 0)
        self.moments[2, 5, :, 2:] = self.gram(4, 1, 0.4 * 8 / 7)
        # One sector of one RGB variant permits only 4 t² <= .01.
        density, exposure = fit_basis(self.moments, self.reference)
        expected = self.reference[0].copy()
        expected[2] += [0.05, 0, -0.05]
        np.testing.assert_allclose(density, expected, atol=1e-8)
        np.testing.assert_allclose(exposure, self.reference[1], atol=1e-8)

    def test_metric_units_do_not_bias_the_relative_error_objective(self):
        import numpy as np
        from .basis import fit_basis

        self.moments[..., 0, :, :] = 10000 * self.gram(0, 1, 0, blue=1)
        self.moments[..., 1, :, :] = self.gram(0, 1, 0.2, blue=1)
        density, _ = fit_basis(self.moments, self.reference)
        # Both red and blue increase. Green moves twice as far to preserve
        # neutral, tripling the penalty compared with opposite changes.
        t = 0.1 / (2 + 5 / 3)
        np.testing.assert_allclose(density[0], [1 + t, -2 * t, t], atol=1e-8)

    def test_invalid_quadratic_or_missing_reference_error_cannot_define_a_fit(self):
        from .basis import fit_basis

        self.moments[:] = self.gram(0, 1, 0.2)
        self.moments[0, 0, 0, 0, 0, 0, 0] = -1
        with self.assertRaisesRegex(ValueError, "positive semidefinite"):
            fit_basis(self.moments, self.reference)
        self.moments.fill(0)
        with self.assertRaisesRegex(ValueError, "positive reference error"):
            fit_basis(self.moments, self.reference)
