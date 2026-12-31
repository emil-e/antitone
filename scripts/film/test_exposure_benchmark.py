"""Synthetic controls for chart ingestion and spectral exposure scoring."""

from hashlib import sha256
from importlib.util import find_spec
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from .materials import LIBRARY, ROOT, read


@unittest.skipUnless(find_spec("numpy"), "requires NumPy for spectral evaluation")
class ExposureBenchmark(unittest.TestCase):
    def test_patch_order_chroma_and_reflectance_survive_resampling(self):
        import numpy as np
        from .benchmarks.athanor import CHARTS, chart

        # A step at 390 nm and a ramp to 730 nm distinguish interpolation from
        # nearest-neighbour sampling, as well as a held tail from extrapolation.
        fields = " ".join(f"SPECTRAL_NM{nm}" for nm in range(380, 731, 10))
        ramp = " ".join(str(i / 100) for i in range(36))
        data = (
            f"BEGIN_DATA_FORMAT\nLAB_C SAMPLE_NAME {fields}\nEND_DATA_FORMAT\n"
            f"BEGIN_DATA\n3 B 0 {'1 ' * 35}\n5 A {ramp}\nEND_DATA\n"
        ).encode()
        cache = ROOT / ".cache"
        cache.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cache) as tmp:
            root = Path(tmp)
            (root / "data").mkdir()
            path = root / "data/sample"
            path.write_bytes(data)
            with patch.dict(CHARTS, {"sample": ("sample", sha256(data).hexdigest())}):
                names, chroma, spectra = chart(root, "sample")
                path.write_bytes(data + b"\n")
                with self.assertRaisesRegex(ValueError, "pinned"):
                    chart(root, "sample")
        np.testing.assert_array_equal(names, ["B", "A"])
        np.testing.assert_array_equal(chroma, [3, 5])
        np.testing.assert_allclose(spectra[0, :3], [0, 0.5, 1])
        np.testing.assert_allclose(spectra[1, 70:], [0.35] * 11)

    @unittest.skipUnless(
        find_spec("scipy") and find_spec("colour"), "requires the film authoring environment"
    )
    def test_a_grey_metamer_keeps_the_direct_film_difference(self):
        import numpy as np
        from .benchmarks.exposure import compare
        from .projection import standards

        # Add power at 400 nm and cancel its XYZ contribution at three other
        # wavelengths. Every XYZ-only predictor must see exactly half white.
        inputs = standards()
        light = inputs[:, 4]
        observer = light[:, None] * inputs[:, 1:4]
        change = np.zeros_like(light)
        change[4] = 0.4
        bands = [14, 33, 45]
        change[bands] = np.linalg.solve(observer[bands].T, -0.4 * observer[4])
        stock = "kodak_gold_200"
        scores = compare(inputs, "D55", [stock], (0.5 + change)[None, :])

        sensitivity = read(LIBRARY / "negative" / f"{stock}.json")["response"]["sensitivity"]
        delta = (change * light) @ sensitivity
        direct_ratio = 1 + delta / (0.5 * (light @ sensitivity))
        expected = np.abs(np.log2(direct_ratio))
        self.assertGreater(expected[2], 0)
        for model in ("catalogue", "bare", "formation"):
            # Reported errors are rounded to five decimal places.
            np.testing.assert_allclose(scores[model]["rgb_rms"], expected, atol=5e-6, rtol=0)
