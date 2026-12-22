"""Controls independent of the private training bank and spectral samples."""

from importlib.util import find_spec
import json
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[2]


@unittest.skipUnless(find_spec("numpy"), "requires NumPy for offline film evaluation")
class SpectralExposure(unittest.TestCase):
    def test_spectrum_projection_matches_upstream_exposures_for_each_reference_white(self):
        import numpy as np
        from .exposure import reconstruct
        from .spectra import load_catalogue

        catalogue, irradiance, remaps = load_catalogue(ROOT / "assets/spektrafilm")
        controls = json.loads((ROOT / "tests/fixtures/spektrafilm/conformance.json").read_bytes())
        for name in ("kodak_gold_200", "kodak_vision3_500t"):
            profile = next(p for p in catalogue["negative"] if p["id"] == name)
            case = next(c for c in controls["cases"] if c["negative"] == name)
            xyz = np.asarray(case["input"]) @ np.asarray(profile["matrix"]).T
            lit = xyz[:, 1] > 0
            spectra = reconstruct(xyz[lit], irradiance, remaps[profile["illuminant"]])
            log_h = np.log10(spectra @ profile["sensitivity"] + 1e-10)
            np.testing.assert_allclose(log_h, np.asarray(case["film_h"])[lit], rtol=0, atol=1e-10)

    def test_window_changes_only_the_prediction_not_the_measured_reference(self):
        import numpy as np
        from .exposure import exposure_error

        # First row is white. A perfect reconstruction plus a window that removes
        # the second band doubles the first sample's relative red-layer response.
        measured = np.array([[1.0, 1.0], [1.0, 0.0], [0.2, 0.2]])
        recovered = measured * 5
        bare = np.array([[1.0, 1.0, 1.0], [1.0, 0.0, 2.0]])
        windowed = bare * [[1.0], [0.0]]
        np.testing.assert_allclose(exposure_error(measured, recovered, bare, bare), 0, atol=1e-15)
        np.testing.assert_allclose(
            exposure_error(measured, recovered, bare, windowed),
            np.log10([[2, 1, 3], [1, 1, 1]]),
            atol=1e-15,
        )
