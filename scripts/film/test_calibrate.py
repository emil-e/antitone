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
        light = (10.0 - 1e-10) * np.array([[0.25], [4.0]])
        expected = np.log10(light + 1e-10) * [1, 1, 1.5]
        np.testing.assert_allclose(film.midscale, expected)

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

    def test_scanner_banks_reject_the_old_population_and_mixed_camera_counts(self):
        from contextlib import redirect_stdout
        from io import StringIO
        from pathlib import Path
        from tempfile import TemporaryDirectory
        from types import SimpleNamespace
        from unittest.mock import patch
        import numpy as np
        from . import calibrate

        with (
            TemporaryDirectory() as directory,
            patch.object(calibrate, "read_apd", return_value=self.apd),
        ):
            path = Path(directory) / "bank.npz"
            args = SimpleNamespace(apd=None, frontier=None, bank=path, rgb_bank=None)
            np.savez(path, camera=np.zeros((66, 3, 3)), css=np.zeros((66, 81, 3)))
            with self.assertRaisesRegex(ValueError, "camera"):
                calibrate.candidates(args)

            args.bank, args.rgb_bank = None, path
            np.savez(path, camera=np.zeros((48, 3, 3)), css=np.zeros((66, 81, 3)))
            with redirect_stdout(StringIO()), self.assertRaisesRegex(ValueError, "css"):
                calibrate.candidates(args)

    def test_scanner_fits_sensor_density_in_net_printing_coordinates(self):
        import numpy as np
        from .fit import rgb_scanners, scanner

        # The APD meter sees three isolated bands. A white scan mixes them,
        # whereas separated RGB selects the same bands as the meter.
        camera = np.stack((self.eye, self.cycle))
        css = np.stack([self.dyes @ self.cycle.T + self.dyes] * 2)
        bands = np.stack([self.dyes] * 2)
        white = np.ones((38, len(self.dyes)))
        film = ("kodak_gold_200", self.dyes @ [0.2, 0.6, 1.0], self.dyes, self.dyes.any(1))
        fit = scanner([film], self.apd, camera, css, white, bands)
        self.assertEqual(fit.shape, (10, 189))
        np.testing.assert_allclose(fit[1:], 0, atol=1e-12)
        response = fit[0].reshape(7, 9, 3)
        np.testing.assert_allclose(response[-1, :3], self.eye, atol=1e-12)
        np.testing.assert_allclose(response[-1, 3:], 0, atol=1e-12)

        # Broadband density is not quadratic. Rather than expecting exact
        # interpolation, check least-squares orthogonality against the true
        # transmitted flux for the training population.
        random = np.random.default_rng(43326)
        density = (random.uniform(0, 1.5, (384, 1)) + random.normal(0, 0.27, (384, 3))).clip(
            0, 1.85
        )
        light = 10 ** -film[1]
        flux = (light * 10 ** (-density @ self.dyes.T)) @ css[0]
        expected = -np.log10(flux / (light @ css[0]))
        terms = np.column_stack((density, density**2, density * np.roll(density, -1, axis=1)))
        for polynomial in response[:-1]:
            residual = terms @ polynomial - expected
            np.testing.assert_allclose(terms.T @ residual, 0, atol=1e-10)

        # With one emitter per wavelength and unit primary sensitivity, even
        # unequal emitter powers balance back to the same white measurement.
        rgb, summed = rgb_scanners([film], self.apd, camera, css, bands * [3, 1, 0.5])
        np.testing.assert_allclose(summed, response[-1], atol=1e-12)
        np.testing.assert_allclose(rgb, fit[:, :27], atol=1e-12)

        with self.assertRaisesRegex(ValueError, "primary channel"):
            rgb_scanners([film], self.apd, camera, css, bands * [0, 1, 1])

    def test_ordered_rgb_sums_all_photosites_under_each_emitter(self):
        import numpy as np
        from .fit import rgb_sensors

        css = np.array([[[1, 2, 4], [3, 0, 1]]])
        bands = np.array([[[4, 1, 0], [1, 0, 2]]])
        _, summed = rgb_sensors(css, bands)
        np.testing.assert_array_equal(summed[0, 0], [[28, 7, 0], [4, 0, 8]])

    def test_donor_adjustment_matches_net_midscale_and_keeps_dye_ratios(self):
        import numpy as np
        from .optics import adjusted

        support = self.dyes.any(1)
        support[30] = True
        dyes = self.dyes.copy()
        dyes[30] = [0.15, 0.4, 0.3]
        mid = dyes @ [0.4, 0.6, 0.8]
        mid[30] += 0.04
        actual = adjusted(dyes, mid, support)
        mix = np.linalg.lstsq(dyes[support], mid[support], rcond=None)[0]
        np.testing.assert_allclose(actual[support] @ mix, mid[support])
        np.testing.assert_allclose(actual[30] / actual[30, 0], dyes[30] / dyes[30, 0])
        with self.assertRaisesRegex(ValueError, "positive dye mixture"):
            adjusted(dyes * [1, 1, 0], mid, support)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for reference calibration")
    def test_reference_matches_net_grey_before_scaling_each_donor_direction(self):
        import numpy as np
        from .fit import Observation
        from .reference import match_grey

        # The base passes twice as much light in the second red band. Equal
        # sensor weights at the lamp are unequal at the base and again at grey.
        base = np.array([np.log10(2), 0, 0.1, 0.2])
        dyes = np.array([[0.5, 0, 0], [1.5, 0, 0], [0, 1, 0], [0, 0, 1]])
        support = np.ones(4, dtype=bool)

        def observe(density, dyes, support):
            light = self.eye[[0, 0, 1, 2]] * 10 ** -density[:, None]
            return Observation(light[support], dyes[support])

        red = 10 ** -np.array([0.2, 0.6]) * [1, 2]
        target = np.array([-np.log10(red.sum() / 3), 0.3, 0.4])
        gains = np.array([2.0, 1.0, 0.5])
        grey, directions = match_grey(base, dyes, support, target, gains, observe)
        np.testing.assert_allclose(grey - base, [0.2, 0.6, 0.3, 0.4], atol=1e-12, rtol=0)
        red_step = red @ directions[:2] / red.sum()
        measured = np.vstack((red_step, directions[2:]))
        np.testing.assert_allclose(measured, np.diag(gains), atol=1e-12, rtol=0)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for reference calibration")
    def test_reference_neutrality_belongs_to_the_meter_not_each_print_band(self):
        import numpy as np
        from .fit import Observation
        from .reference import solve

        # The red meter averages two bands with unequal absorption. A stop
        # of attenuation in the integrated light is not a stop in either band.
        meter = Observation(
            self.eye[[0, 0, 1, 2]],
            np.array([[0.5, 0, 0], [1.5, 0, 0], [0, 2, 0], [0, 0, 1]]),
        )
        offsets = np.array([[0, 0, 0], [0.3] * 3, [-0.3] * 3, [0.1, 0.2, -0.3]])
        red, green, blue = solve(meter, offsets).T
        flux = (10 ** (-0.5 * red) + 10 ** (-1.5 * red)) / 2
        measured = np.column_stack((-np.log10(flux), 2 * green, blue))
        # Equal changes keep unit slope; the mean-zero last step retains
        # the original green differential of two.
        expected = offsets.copy()
        expected[-1, 1] = 0.4
        np.testing.assert_allclose(measured, expected, atol=1e-12, rtol=0)
        self.assertLess(0.5 * red[1], 0.3)
        self.assertGreater(1.5 * red[1], 0.3)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for the Frontier band optimizer")
    def test_frontier_bands_follow_the_corrected_observation_not_the_uncorrected_target(self):
        import numpy as np
        from .fit import rows
        from .receiver import fit_bands

        films = {"a": self.film()}
        delta = np.zeros_like(self.dyes)
        # Only the red band sees appreciable green dye, and the software
        # correction moves that response to a different output row.
        response = self.eye.copy()
        response[0] = [0.85, 0.15, 0]
        target = self.cycle @ response
        sensor = fit_bands(films, self.dyes, delta, self.cycle, target)
        result = self.cycle @ rows(films["a"].observe(sensor, self.dyes).weights.T @ self.dyes)
        # The regularized Gaussian model cannot give an exact step spectrum.
        self.assertLess(np.linalg.norm(result - target), np.linalg.norm(self.cycle - target) / 3)
        np.testing.assert_allclose(result.sum(1), 1)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for the Frontier receiver")
    def test_frontier_fits_chromatic_curvature_after_integration_and_software_correction(self):
        import numpy as np
        from .receiver import receiver

        # The scanner's first band averages red and green transmission.
        # Distinct base attenuations cancel under the matching illumination.
        base = self.dyes @ [0.2, 0.6, 1.0]
        film = ("kodak_gold_200", base, self.dyes, self.dyes.any(1))
        sensor = self.dyes * (10**base)[:, None]
        sensor[:, 0] += sensor[:, 1]
        anchors = {film[0]: (np.full(3, 0.7), np.ones(3))}
        terms = receiver([film], self.apd, sensor, self.cycle, anchors)

        # After cycling, red reads G, green reads B and blue reads the
        # broadband mixture. Compare unseen offsets to the exact flux ratio.
        for u, v, g in [(0.4, -0.1, 0.1), (-0.4, 0.2, -0.2), (0.25, 0.3, 0.4)]:
            actual = [u, 0, v] + np.array([u, v, u * u, u * v, v * v, u * g, v * g]) @ terms
            np.testing.assert_allclose(actual[:2], [0, v], atol=1e-12)
            self.assertAlmostEqual(actual[2], -np.log10((1 + 10**-u) / 2), delta=0.005)

    @unittest.skipUnless(find_spec("scipy"), "requires SciPy for the Frontier receiver")
    def test_frontier_balances_the_corrected_neutral_slope_in_apd_units(self):
        import numpy as np
        from .receiver import receiver

        # The scanner sees the meter's three narrow bands. The software
        # averages R and G in OD, but a balanced step adds twice as much R.
        film = ("kodak_gold_200", np.zeros(len(self.dyes)), self.dyes, self.dyes.any(1))
        correction = self.eye.copy()
        correction[0] = [0.5, 0.5, 0]
        anchors = {film[0]: (np.array([0.6, 0.7, 0.8]), np.array([2.0, 1.0, 0.5]))}
        terms = receiver([film], self.apd, self.dyes, correction, anchors)
        # The normalized response is (2R + G)/3, i.e. R − (R − G)/3.
        expected = np.zeros((7, 3))
        expected[0, 0] = -1 / 3
        np.testing.assert_allclose(terms, expected, atol=1e-12)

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
