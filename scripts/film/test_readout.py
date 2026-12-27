"""Independent spectral controls and pinned Spektrafilm scan comparisons."""

from importlib.util import find_spec
import json
import unittest
import zlib

from .materials import LIBRARY, ROOT, read


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "scipy", "colour", "PyOpenColorIO")),
    "requires the numerical film authoring environment",
)
class Readout(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        from .readout import AuthoringReference

        cls.reference = AuthoringReference()

    def test_spectral_neutral_uses_the_whole_illuminant_even_with_missing_bands(self):
        import numpy as np
        from .readout import _view

        white = np.array([0.95, 1, 1.09])
        response = {
            "viewing_illuminant": "D50",
            "base": [0.2] * 81,
            "dyes": [[1, 1, 1]] * 81,
        }
        cmy = np.array([[0.2, 0.5, 0.1]])
        # One optical density over the full spectrum admits 10% of white.
        xyz = _view(response, white)(cmy)[0]
        np.testing.assert_allclose(xyz, white / 10, atol=2e-10, rtol=0)
        # A missing band near peak luminous efficiency should reduce Y,
        # not be counted as transparent or excluded from the reference.
        response["base"][(555 - 380) // 5] = None
        self.assertLess(_view(response, white)(cmy)[0, 1], 0.099)

    def test_direct_grey_and_encoded_grid_match_the_source_export_for_both_viewing_lights(self):
        import numpy as np

        directory = ROOT / "assets/spektrafilm"
        source = json.loads(zlib.decompress((directory / "catalog.json.z").read_bytes()))
        for key in ("kodak_2383", "kodak_ektacolor_edge"):
            with self.subTest(paper=key):
                paper = next(item for item in source["paper"] if item["id"] == key)
                response = read(LIBRARY / "paper" / (key + ".json"))["response"]
                np.testing.assert_allclose(
                    self.reference.grey_log_h(response),
                    paper["positive_gray_logH"],
                    atol=1e-10,
                    rtol=0,
                )
                curves = np.asarray(response["density_curves"])
                data = self.reference.table(
                    response, curves.min(axis=0), curves.max(axis=0), source["scanner_size"]
                )
                expected = (directory / paper["scanner_file"]).read_bytes()
                # Compare the actual float32 payload, independent of zlib version.
                np.testing.assert_array_equal(
                    np.frombuffer(zlib.decompress(data), "<f4"),
                    np.frombuffer(zlib.decompress(expected), "<f4"),
                )

    def test_paper_too_dark_for_the_grey_target_cannot_be_calibrated(self):
        response = read(LIBRARY / "paper/kodak_2383.json")["response"]
        response["base"] = [3.0] * 81
        with self.assertRaisesRegex(ValueError, "grey"):
            self.reference.grey_log_h(response)
