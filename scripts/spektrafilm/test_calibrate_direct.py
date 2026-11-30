"""Target composition and fitting-sample eligibility for the direct-paper tool."""

from importlib.util import find_spec
import unittest
from unittest.mock import Mock, patch


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "PyOpenColorIO", "scipy")),
    "requires the direct-paper calibration dependencies",
)
class CalibrationTargets(unittest.TestCase):
    def test_paper_supplies_direction_but_never_chroma_or_lightness(self):
        import numpy as np
        from .calibrate_direct import target

        paper = Mock()
        paper.render.side_effect = [
            np.tile([50.0, -2.0, 1.0], (3, 1)),
            np.array([[53, -2, -5], [56, -2, -29], [60, -2, 1]], dtype=float),
        ]
        paper.reference.side_effect = [
            np.tile([48.0, 12.0, 16.0], (3, 1)),
            np.tile([50.0, 0.0, 0.0], (3, 1)),
        ]

        aim, chroma = target(paper, np.tile([0.15, 0.24, 0.33], (3, 1)))

        # The paper has less, more, and zero chroma. Only the direction may
        # change; with no paper direction the reference provides it as well.
        np.testing.assert_allclose(aim, [[48, -2, -19], [48, -2, -19], [48, 10, 17]])
        np.testing.assert_allclose(chroma, 20)

    def test_cutoff_selects_the_contiguous_fitting_segment_without_changing_targets(self):
        import numpy as np
        from . import calibrate_direct as cal

        path = np.arange(15).reshape(5, 3)
        # Same chroma at L*=50 and L*=30: eligibility must depend on lightness.
        aim = np.array([[50, 0, 0], [50, 14, 0], [30, 14, 0], [50, 14, 0], [50, 12, 0]])
        paper = Mock()
        paper.reachable.side_effect = lambda *_: np.array([True, True, True, True, False])
        config = {
            "fitting_anchors": {"foliage": [{}]},
            "holdout_anchors": {"foliage": [{}]},
            "density_inset": 0.03,
            "reachable_delta_e76": 0.08,
        }
        papers = {"paper": paper}

        with (
            patch.object(cal, "paths", return_value=[(path, 0)]),
            patch.object(cal, "target", return_value=(aim, aim[:, 1])),
        ):
            fit, count = cal.make_suite(
                config, papers, "fitting", ["paper"], max_chroma_per_lightness=0.30
            )
            holdout, _ = cal.make_suite(config, papers, "holdout", ["paper"])

        self.assertEqual(count, {"foliage": [1]})
        np.testing.assert_array_equal(fit["foliage"][0][1], path[1:2])
        np.testing.assert_array_equal(fit["foliage"][0][2], aim[1:2])
        np.testing.assert_array_equal(holdout["foliage"][0][2], aim[1:4])
