"""Analytic controls for refitting without camera, Academy or Frontier source files."""

from importlib.util import find_spec
import unittest


@unittest.skipUnless(find_spec("numpy"), "requires NumPy for offline calibration")
class Calibration(unittest.TestCase):
    def setUp(self):
        import numpy as np
        from .fit import WAVELENGTH

        # Three supported wavelengths, one per dye. Printing density reads
        # each dye directly; the alternate observer cycles their order.
        self.eye = np.eye(3)
        self.cycle = self.eye[[1, 2, 0]]
        self.dyes = (WAVELENGTH[:, None] == [630, 540, 455]).astype(float)
        self.apd = np.column_stack((WAVELENGTH, self.dyes))

    def film(self, slopes=(1, 1, 1), inhibition=None):
        import numpy as np
        from .fit import Film

        stock = {
            "dyes": self.dyes,
            "base": np.zeros(len(self.dyes)),
            "support": self.dyes.any(axis=1),
            "gamma": np.ones(3),
            "log_exposure": [0, 2],
            "density_curves": [[0] * 3, [2] * 3],
            "DIR_matrix": np.zeros((3, 3)) if inhibition is None else inhibition,
            "pre_DIR_curves": [[0] * 3, 2 * np.array(slopes)],
        }
        return Film(stock, np.full(3, 10.0 - 1e-10))

    def test_neutral_projection_uses_remapped_chromaticity_and_restores_brightness(self):
        import numpy as np
        from .calibrate import grey_exposure

        # X=Y=Z=.18 -> tc=(4/9,1/2). An affine remap and spectrum make
        # interpolation exact without reproducing the lookup code here.
        u, v = np.mgrid[0:1:10j, 0:1:10j]
        remap = np.stack((v / 2, u), axis=-1)
        spectra = np.stack((1 + u, 1 + v, u + v), axis=-1) @ self.dyes.T
        profile = {"matrix": self.eye.tolist(), "sensitivity": self.dyes.tolist()}
        expected = 0.54 * np.array([1.25, 1 + 4 / 9, 0.25 + 4 / 9])
        np.testing.assert_allclose(grey_exposure(profile, spectra, remap), expected, rtol=1e-14)

    def test_directional_inhibition_acts_on_the_receiver_before_the_second_curve(self):
        import numpy as np

        inhibition = np.zeros((3, 3))
        inhibition[0, 2] = 0.25
        film = self.film((1, 1, 2), inhibition)
        np.testing.assert_allclose(film.grey, [1, 1, 1.5])
        np.testing.assert_allclose(film.bright, np.array([1, 1, 1.5]) * (1 + np.log10(4)))

    def test_ridge_shrinks_the_camera_difference_but_preserves_the_mean(self):
        import numpy as np
        from .fit import ridge

        features = np.stack((self.eye.ravel(), self.cycle.ravel()))
        targets = np.array([[1.0], [3.0]])
        fitted = ridge(features, targets)
        observed = fitted[0] + features @ fitted[1:]
        # A rank-one centred design has just one nonzero eigenvalue, the
        # whole trace. The fitted contrast is reduced by 1/(1+0.1/6).
        np.testing.assert_allclose(observed[:, 0], [2 - 60 / 61, 2 + 60 / 61])

    def test_white_tangent_is_refined_at_nominal_contrast_but_encodes_measured_neutral(self):
        import numpy as np
        from .fit import calibrated_forward

        # B' = B + B(R-G)/4. Along a neutral ramp the response is identity,
        # but the blue derivative at B = 0.8 × 0.50/0.60 adds (dR-dG)/6.
        polynomial = np.zeros((9, 3))
        polynomial[:3] = self.eye
        polynomial[7:, 2] = [-0.25, 0.25]
        neutral = np.full(3, 0.45)
        forward = calibrated_forward(self.eye, neutral, polynomial)
        expected = self.eye.copy()
        expected[2, :2] = [1 / 6, -1 / 6]
        np.testing.assert_allclose(forward, expected * (0.45 / 0.60), atol=1e-14)

    def test_scanner_encodes_uncorrected_neutral_in_calibrated_sensor_rows(self):
        import numpy as np
        from .fit import scanner

        films = {"kodak_gold_200": self.film((1, 2, 4))}
        camera = np.stack((self.eye, self.cycle))
        css = np.stack([self.dyes @ self.cycle.T] * 2)
        white = np.ones((38, len(self.dyes)))
        bands = np.ones((2, *self.dyes.shape))
        # Adjust both forward observations, but leave the neutral ramp alone.
        delta = 0.2 * (self.dyes @ self.cycle - self.dyes)
        fit = scanner(films, self.apd, camera, css, white, bands, delta)

        # Both cameras have the same measured sensitivities. The intercept
        # carries the whole fit, with no nonlinear terms or residual bend.
        self.assertEqual(fit.shape, (10, 117))
        np.testing.assert_allclose(fit[1:], 0, atol=1e-12)
        # The sensor cycles the dye slopes to (2, 4, 1), geometric mean 2.
        rgb = np.diag([1, 2, 0.5]) @ self.cycle
        for forward, bend in fit[0, :-9].reshape(6, 2, 3, 3):
            np.testing.assert_allclose(forward, rgb * (0.50 / 0.60), atol=1e-12)
            # Roundoff in a second difference with step 5e-4 is amplified by 4e6.
            np.testing.assert_allclose(bend, 0, atol=1e-8)
        np.testing.assert_allclose(fit[0, -9:].reshape(3, 3), rgb, atol=1e-12)

    def test_adjusted_records_remove_negative_components_without_changing_the_pair(self):
        import numpy as np
        from .fit import adjusted_pair

        exposure = 2 * self.eye - 0.4 * self.cycle
        basis = 0.9 * self.eye + 0.1 * self.cycle
        density = self.eye + 0.3 * self.cycle.T
        records, receiver = adjusted_pair(exposure, density, basis)
        self.assertLess((exposure @ basis).min(), -0.1)
        self.assertGreaterEqual((records @ basis).min(), -1e-14)
        np.testing.assert_allclose(records.sum(1), exposure.sum(1))
        np.testing.assert_allclose(receiver @ records, density @ exposure, atol=1e-14)

    def test_flash_reduces_one_paper_pairs_sensitivity_before_averaging(self):
        import numpy as np
        from .fit import paper

        films = {"a": self.film(), "b": self.film()}
        pairs = [
            {"negative": "a", "paper": "p", "weights": self.dyes, "preflash": 0},
            {"negative": "b", "paper": "p", "weights": self.dyes @ self.cycle.T, "preflash": 0.1},
        ]
        catalogue = {"pairs": pairs, "paper": [{"id": "p"}]}
        _, media = paper(films, self.apd, catalogue, self.eye, self.eye, self.eye)
        # One OD transmits 0.1. Equal preflash halves the local sensitivity.
        np.testing.assert_allclose(media["p"], (2 * self.eye + self.cycle) / 3)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for the Frontier band optimizer")
    def test_frontier_bands_follow_the_corrected_observation_not_the_uncorrected_target(self):
        import numpy as np
        from .receiver import fit_bands, receiver

        films = {"a": self.film()}
        delta = np.zeros_like(self.dyes)
        # Only the red band sees appreciable green dye, and the software
        # correction moves that response to a different output row.
        response = self.eye.copy()
        response[0] = [0.85, 0.15, 0]
        target = self.cycle @ response
        sensor = fit_bands(films, self.dyes, delta, self.cycle, target)
        result = receiver(films, self.apd, sensor, self.cycle, delta, self.eye, self.eye, self.eye)
        # The regularized Gaussian model cannot give an exact step spectrum.
        self.assertLess(np.linalg.norm(result - target), np.linalg.norm(self.cycle - target) / 3)
        np.testing.assert_allclose(result.sum(1), 1)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for the Frontier bands")
    def test_wider_red_preserves_the_tapered_centroid_and_both_other_bands(self):
        import numpy as np
        from .fit import WAVELENGTH
        from .receiver import bands, broaden_red

        fitted = bands([636, 525, 441], [62, 63, 80])
        sensor = broaden_red(fitted)
        np.testing.assert_array_equal(sensor[:, 1:], fitted[:, 1:])
        centroid = np.average(WAVELENGTH, weights=fitted[:, 0])
        self.assertAlmostEqual(np.average(WAVELENGTH, weights=sensor[:, 0]), centroid)
        width = np.sqrt(np.average((WAVELENGTH - centroid) ** 2, weights=sensor[:, 0]))
        self.assertAlmostEqual(width, 33.7, delta=0.1)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for the Frontier receiver")
    def test_stock_scale_matches_the_mean_corrected_span_not_the_mean_inverse(self):
        import numpy as np
        from .receiver import stock_scale

        films = {"a": self.film(), "b": self.film((1, 2, 4))}
        correction = self.eye.copy()
        correction[0] = [1.5, -0.5, 0]
        # Corrected channel slopes are (1,1,1) and (0.5,2,4). One code
        # scale maps their four-stop ensemble mean to the reference span.
        expected = 320 / (np.log10(16) * 9.5 / 6)
        self.assertAlmostEqual(stock_scale(films, self.dyes, correction, 320), expected)
        with self.assertRaisesRegex(ValueError, "midtone"):
            stock_scale({"flat": self.film((1, 0, 1))}, self.dyes, self.eye, 320)

    def test_rejects_malformed_bank_fields_and_channels_blind_to_the_film_base(self):
        import numpy as np
        from .inputs import array

        for value in (np.zeros((2, 3)), self.eye * np.nan, self.eye * 1j):
            with self.assertRaisesRegex(ValueError, "target"):
                array({"target": value}, "target", (3, 3))
        sensor = self.dyes.copy()
        sensor[:, 1] = 0
        with self.assertRaisesRegex(ValueError, "positive flux"):
            self.film().observe(sensor, self.dyes)
