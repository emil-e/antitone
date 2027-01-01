"""Controls for the broadband comparison, without external measurements."""

from importlib.util import find_spec
import unittest
from unittest.mock import patch


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "scipy", "colour", "PyOpenColorIO")),
    "requires the film authoring environment",
)
class BroadbandBenchmark(unittest.TestCase):
    def test_installed_camera_and_default_positive_match_rust_probe(self):
        import numpy as np
        from .benchmarks import broadband as b

        # crates/core/tests/camera_inversion.rs, 6500 K, before grade.
        camera = np.array(
            [
                [0.8767175580708746, 0.3018477786064227, -0.1785653305505068],
                [-0.02715515093509285, 1.388610987488144, -0.3614556452257823],
                [0.001892225308476811, -0.15268496171037918, 1.15079274266198],
            ]
        )
        matrix = b.rows(np.linalg.inv(camera))[None]
        fits = dict(b.models(b.scanner.SCAN, matrix, np.eye(3)[None]))
        density = b.recover(np.array([[[0.51, 0.44, 0.38]]]), fits["camera-matrix"])
        np.testing.assert_allclose(
            b.positive(density, b.film_basis())[0, 0],
            [0.3310342743225577, 0.13472366529855578, 0.08122844279795029],
            atol=2e-12,
            rtol=0,
        )

    def test_wrong_profiles_reassign_each_device_once_without_fixed_points(self):
        import numpy as np
        from .benchmarks import broadband as b

        systems = b.triangles()
        sensors = systems / systems.sum(1, keepdims=True)
        icc = b.broadband.local_rows(sensors, b.broadband.medium("2393"))
        fits = dict(b.models(b.scanner.SCAN, b.broadband.to_ap1(icc), icc))
        np.testing.assert_allclose(fits["camera-matrix"], fits["camera-icc"])
        assignments = []
        for label in ("matrix", "icc"):
            matched, wrong = fits[label], fits[label + "-wrong"]
            same = (matched[:, None] == wrong).all(axis=(2, 3))
            np.testing.assert_array_equal(same.sum(0), 1)
            np.testing.assert_array_equal(same.sum(1), 1)
            self.assertFalse(same.diagonal().any())
            assignments.append(same)
        np.testing.assert_array_equal(*assignments)

    def test_gold_and_simulations_use_their_own_folds_and_a_separate_pick(self):
        import numpy as np
        from .benchmarks import broadband as b

        # Use the same three supported wavelengths for scanner and meter.
        sensor = (b.WAVELENGTH[:, None] == [620, 530, 460]).astype(float)
        apd = np.column_stack([b.WAVELENGTH, sensor])
        gold = np.full((3, len(sensor)), 0.5)
        chart = np.full((2, len(sensor)), 0.18)
        with (
            patch.object(b.scanner, "transmission", return_value=(gold, gold)),
            patch.object(b.athanor, "chart", return_value=(None, None, chart)),
        ):
            full, held, *simulated = b.negatives(None, apd)
        self.assertIsNone(full[1])
        self.assertEqual(held[1], "kodak_gold_200")
        self.assertEqual([omit for _, omit, *_ in simulated if omit], list(b.STILLS))
        for _, _, film, truth in simulated:
            np.testing.assert_allclose(b.scanner.density(film, sensor), truth, atol=1e-14)
            self.assertEqual(len(truth), 7)
            np.testing.assert_allclose(truth[2], truth[-1])

    def test_neutral_subtraction_and_gamma_balance_remove_different_errors(self):
        import numpy as np
        from .benchmarks import broadband as b

        truth = np.array([[0.5, 0.4, 0.7], [0.6, 0.8, 0.4], [0.6, 0.6, 0.6]])
        estimate = np.stack([truth + [0.1, 0, 0], truth * [1.25, 1, 0.8]])
        offset, scale = b.scores(estimate, truth, b.film_basis(), lambda rgb: rgb)
        np.testing.assert_allclose(offset[:3], [0.1, 0.1, 0], atol=1e-14)
        # The third patch is picked but not scored. Its 0.15 error would
        # otherwise move the median of [0.14, 0.15] to 0.15.
        self.assertAlmostEqual(scale[0], 0.145)
        self.assertGreater(scale[2], 0)
        self.assertGreater(scale[4], 0)
        self.assertAlmostEqual(scale[5], 0)

    def test_manual_balance_clips_in_control_coordinates_before_exposure(self):
        import numpy as np
        from .benchmarks import broadband as b

        cones = b.CONES.sum(0) * np.exp([-2, 0, 2])
        rgb = cones @ np.linalg.inv(b.CONES)
        gain, limited = b.placement(rgb[None])
        self.assertTrue(limited[0])
        delta = np.log(gain[0, 0] / gain[0, 2])
        self.assertAlmostEqual(delta, np.sqrt(2) * 1.5)
        placed = (cones * gain[0]) @ np.linalg.inv(b.CONES)
        self.assertAlmostEqual(placed @ b.AP1[1], 0.18)
