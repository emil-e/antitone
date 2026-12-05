"""Direct-paper sample selection and separation of chroma and hue errors."""

from importlib.util import find_spec
import unittest
from unittest.mock import Mock, patch


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "PyOpenColorIO", "scipy")),
    "requires the direct-paper calibration dependencies",
)
class CalibrationTargets(unittest.TestCase):
    def test_eligibility_uses_lightness_and_chroma_but_keeps_original_hue(self):
        import numpy as np
        from . import calibrate_direct as cal

        paper = Mock()
        paper.reference.return_value = np.array(
            [[50.0, 12.0, 16.0], [50.0, -16.0, 12.0], [50.0, 40.0, 0.0]]
        )
        rgb = np.arange(9).reshape(3, 3) / 10
        with patch.object(cal, "Gamut") as factory:
            factory.return_value.reachable.return_value = np.array([True, True, False])
            selected, target, total = cal.eligible(paper, 0.08, {"red": rgb})["red"]

        self.assertEqual(total, 3)
        np.testing.assert_array_equal(selected, rgb[:2])
        np.testing.assert_array_equal(target, paper.reference.return_value[:2])
        np.testing.assert_array_equal(cal.lightness_chroma(target), [[50, 20], [50, 20]])

    def test_gamut_accepts_other_hues_but_rejects_unreachable_chroma(self):
        import numpy as np
        from .calibrate_direct import Gamut

        class OneHuePaper:
            low = np.zeros(3)
            high = np.ones(3)

            def density_to_lab(self, density):
                return density * [100.0, 30.0, 0.0]

        targets = np.array([[50.0, -12.0, 16.0], [50.0, -24.0, 32.0]])
        np.testing.assert_array_equal(Gamut(OneHuePaper()).reachable(targets, 0.08), [True, False])

    def test_chroma_and_hue_loss_reconstruct_lab_opponent_error(self):
        import numpy as np
        from .calibrate_direct import squared_errors

        target = np.tile([60.0, 3.0, 4.0], (4, 1))
        actual = np.array(
            [[61.0, 6.0, 8.0], [60.0, -4.0, 3.0], [60.0, -3.0, -4.0], [60.0, 0.0, 0.0]]
        )
        errors = squared_errors(actual, target)
        np.testing.assert_allclose(errors, [[1, 25, 0], [0, 0, 50], [0, 0, 100], [0, 25, 0]])
        np.testing.assert_allclose(
            errors[:, 1:].sum(axis=1), ((actual - target)[:, 1:] ** 2).sum(axis=1)
        )
        neutral = np.array([[60.0, 0.0, 0.0]])
        np.testing.assert_array_equal(squared_errors(actual[:1], neutral), [[1, 100, 0]])
