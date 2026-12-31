"""Controls for the chart comparison without the external measurements."""

from importlib.util import find_spec
import unittest


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "scipy", "colour")),
    "requires the film authoring environment",
)
class InterlayerInhibition(unittest.TestCase):
    def test_only_the_red_and_green_receivers_vary_across_the_sweep(self):
        import numpy as np
        from .benchmarks.inhibition import develop

        # The green curve has twice the slope. At +1 green, its surplus
        # inhibits both neighbours, but only blue uses a surplus-only load.
        response = {"log_exposure": [-1, 2], "density_curves": [[0, 0, 0], [3, 6, 3]]}
        h = np.array([[0, 1, 0], [1, 0, 1], [-1, -1, -1], [1, 1, 1]], dtype=float)
        np.testing.assert_allclose(develop(response, h, None), (h + 1) * [1, 2, 1])
        for multiplier in (2, 3, 4):
            amounts = develop(response, h, multiplier)
            self.assertAlmostEqual(amounts[0, 0], 1 - 0.30 / (1 + 2 * multiplier))
            self.assertAlmostEqual(amounts[0, 1], 4 + 2.4 / (2 + multiplier))
            self.assertAlmostEqual(amounts[0, 2], 1 - 1 / 6)
            self.assertAlmostEqual(amounts[1, 2], 2.25)
            np.testing.assert_allclose(amounts[2:], [[0, 0, 0], [2, 4, 2]])

    def test_s4_agrees_with_print_timing_for_unequal_layer_exposures(self):
        import numpy as np
        from .benchmarks.inhibition import develop
        from .materials import LIBRARY, read
        from .printing import LIGHT_FLOOR, neutral_density

        response = read(LIBRARY / "negative/kodak_gold_200.json")["response"]
        film = dict(response, matrix=np.eye(3))
        # A constant exposure grid sends the print calibrator's grey to
        # deliberately different layers, exercising inhibition in both directions.
        light = np.array([[0.7, 2, 0.4], [3, 0.2, 1]])
        amounts = develop(response, np.log10(light + LIGHT_FLOOR), 4)
        spectrum = response["base"] + amounts @ np.array(response["dyes"]).T
        for row, expected in zip(light, spectrum, strict=True):
            table = np.broadcast_to(row / 0.54, (4, 4, 3))
            np.testing.assert_allclose(
                neutral_density(film, table, 1), expected, atol=1e-12, rtol=0
            )

    def test_grey_placement_excludes_colours_and_gain_excludes_bias_and_brightness(self):
        import numpy as np
        from .benchmarks.inhibition import MODELS, score_frame
        from .fit import Observation

        # Unit slopes and three monochromatic detectors make OD equal to
        # log exposure plus three. Only the grey reveals the +0.2 placement.
        response = {"log_exposure": [-3, 3], "density_curves": [[0, 0, 0], [6, 6, 6]]}
        h = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0]], dtype=float)
        observed = h + 3.2
        observed[1:] += [[1.1, 0, -0.1], [1.1, 2, 0.9]]
        grey = np.array([True, False, False])
        meter = Observation(np.eye(3), np.eye(3))
        scores = score_frame(response, meter, h, observed, grey, ~grey)
        raw, separated, refit, gain = scores[list(MODELS).index("off")]
        self.assertAlmostEqual(raw, (2 * 1.1**2 + 0.1**2 + 2**2 + 0.9**2) / 6)
        self.assertEqual(raw, refit)
        # Centring leaves a measured R-G spread twice the predicted one.
        self.assertAlmostEqual(separated, 1 / 6)
        self.assertAlmostEqual(gain, 0.5)
