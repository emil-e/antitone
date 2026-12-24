"""Synthetic controls for printer-drive reconstruction without vendor files."""

from importlib.util import find_spec
import unittest


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "PyOpenColorIO", "scipy")),
    "requires the offline Frontier authoring packages",
)
class PrinterResponse(unittest.TestCase):
    def test_shaper_keeps_first_plateau_and_grey_ordinate_below_its_tail(self):
        import numpy as np
        from .bake import shaper

        knots = np.linspace(0, 1023, 65)
        raw = np.clip(np.arange(1024) - 27, 36, 960)
        anchor = knots[25]
        output = 32 * shaper(raw, anchor)
        self.assertTrue((output[knots <= 63] == 36).all())
        self.assertEqual(output[25], anchor - 27)
        self.assertTrue((np.diff(output) >= 0).all())
        self.assertGreater(output[-1], output[-2])
        self.assertLess(output[-1], 960)

    def test_response_samples_a_narrow_drive_peak_without_averaging_neighbours(self):
        import numpy as np
        from .bake import P3_XYZ, response, transform

        shapers = np.tile(np.arange(1024, dtype="<u2"), (3, 1))
        table = np.zeros((3, 32, 32, 32), dtype="u1")
        table[..., 16] = 128
        data = shapers.tobytes() + table.tobytes()

        def print_xyz(drive):
            return (drive / 255) @ P3_XYZ

        payload = response(data, shapers.nbytes, 0, [400] * 3, print_xyz)
        volume = np.frombuffer(payload, "<f4").reshape(65, 65, 65, 3)
        # Red code 511.5 falls just short of the peak at printer coordinate 16.
        level = (511.5 / 32 - 15) * 128 / 255
        expected = transform(True, inverse=True)(np.full((1, 3), level))
        np.testing.assert_allclose(volume[0, 0, 32], expected[0], atol=1e-6)

    def test_in_range_luminance_and_colour_direction_survive_radial_compression(self):
        import numpy as np
        from .bake import P3_XYZ, gamut

        rgb = np.array([[0.2, 0.3, 0.4], [1.2, 0.2, -0.5], [0.2, 1.1, 0.1]])
        xyz = rgb @ P3_XYZ
        result = gamut(xyz)
        np.testing.assert_allclose(result[0], rgb[0])
        self.assertTrue(((result > 0) & (result < 1)).all())
        grey = xyz[:, 1:2]
        ratio = (result - grey) / (rgb - grey)
        np.testing.assert_allclose(np.ptp(ratio, axis=1), 0, atol=1e-12)
        np.testing.assert_allclose((result @ P3_XYZ)[:, 1], grey[:, 0], atol=1e-8)

    def test_upper_shoulder_joins_the_identity_smoothly_and_increases_to_white(self):
        import numpy as np
        from .bake import P3_XYZ, gamut, upper_shoulder

        for width in (1 / 1024, 1 / 512):
            knee = 1 - width
            step = width * 1e-5
            near = upper_shoulder(knee + step * np.arange(-1, 2), width)
            self.assertEqual(near[1], knee)
            np.testing.assert_allclose(np.diff(near) / step, 1, atol=2e-5)
            ramp = np.linspace(knee - width, 1, 257)
            output = upper_shoulder(ramp, width)
            self.assertTrue((np.diff(output) > 0).all())
            self.assertEqual(output[-1], 1 - width / 2)

        # The P3 gamut step must use this continuation on its neutral axis.
        grey = np.linspace(1 - 2 / 512, 1, 257)[:, None] * np.ones(3)
        result = gamut(grey @ P3_XYZ)
        self.assertTrue((np.diff(result, axis=0) > 0).all())
        np.testing.assert_allclose(result, upper_shoulder(grey, 1 / 512), atol=1e-8)

    def test_over_white_luminance_lands_below_the_inverse_display_limit(self):
        import numpy as np
        from .bake import P3_XYZ, gamut

        rgb = np.array([[0.2, 1.4, 0.1], [1.5, 1.5, 1.5]])
        output = gamut(rgb @ P3_XYZ)
        self.assertTrue(((output > 0) & (output < 1)).all())
        np.testing.assert_allclose(output[1], 1 - 1 / 1024)
