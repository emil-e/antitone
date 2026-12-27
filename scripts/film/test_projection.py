"""Controls for projection from illuminant, spectral sensitivity and grey placement."""

from importlib.util import find_spec
import json
from pathlib import Path
import tempfile
import unittest
import zlib

from .materials import LIBRARY, ROOT, read


@unittest.skipUnless(
    all(find_spec(name) for name in ("numpy", "scipy", "colour")),
    "requires the numerical film authoring environment",
)
class Projection(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        from .projection import PRIOR

        cls.provenance = read(LIBRARY / "illumination/provenance.json")
        cls.prior = (LIBRARY / PRIOR).read_bytes()

    def test_observer_layers_recover_interior_xyz_ratios_under_both_stock_whites(self):
        import numpy as np
        from .projection import project, standards
        from .spectra import sample_table

        source = json.loads(
            zlib.decompress((ROOT / "assets/spektrafilm/catalog.json.z").read_bytes())
        )
        matrices = {p["illuminant"]: p["matrix"] for p in source["negative"]}
        observer = standards()[:, 1:4]
        stocks = {}
        for name, illuminant, sensitivity in [
            ("day", "D55", observer),
            ("tungsten", "T", observer),
            ("reversed", "D55", observer[:, ::-1]),
        ]:
            stocks[name] = {
                "response": {"sensitivity": sensitivity.tolist()},
                "calibration": {"illuminant": illuminant, "grey": [1, 2, 3]},
            }

        # Two interior chromaticities on the triangular grid: the gamut mapping
        # leaves both alone. The layer-specific grey scale cancels in their ratio.
        def xyz(i, j):
            width = (i / 191) ** 0.5
            return np.array([1 - width, width * j / 191, width * (1 - j / 191)])

        a, b = (74, 103), (86, 112)
        ratio = xyz(*a) / xyz(*b)
        projected = list(project(stocks, self.provenance, self.prior))
        self.assertEqual([name for name, _, _ in projected], list(stocks))
        for name, matrix, grid in projected:
            with self.subTest(name=name):
                reference = matrices[stocks[name]["calibration"]["illuminant"]]
                np.testing.assert_allclose(matrix, reference, rtol=0, atol=1e-14)
                self.assertEqual(grid.shape, (192, 192, 3))
                self.assertEqual(grid.dtype, np.dtype("<f4"))
                table = grid.astype(float)
                grey = sample_table(0.18 * np.sum(reference, axis=1), table)
                np.testing.assert_allclose(grey, [1, 2, 3], rtol=2e-7)
                expected = ratio[::-1] if name == "reversed" else ratio
                np.testing.assert_allclose(table[a] / table[b], expected, rtol=2e-7)

    def test_rejects_nonresponsive_layer_and_ambiguous_grey_placement(self):
        import numpy as np
        from .projection import project

        sensitivity = np.ones((81, 3))
        stock = {
            "response": {"sensitivity": sensitivity},
            "calibration": {"illuminant": "D55", "grey": [1]},
        }
        with self.assertRaisesRegex(ValueError, "grey"):
            next(project({"test": stock}, self.provenance, self.prior))
        stock["calibration"]["grey"] = [1, 1, 1]
        sensitivity[:, 0] = 0
        with self.assertRaisesRegex(ValueError, "sensitivity"):
            next(project({"test": stock}, self.provenance, self.prior))

    def test_exposure_benchmark_uses_the_compiled_table_and_matching_stock_white(self):
        import numpy as np
        from .exposure import evaluate
        from .projection import standards

        wavelengths, x, y, z, d55 = standards()[:, :5].T
        neutral = np.full_like(d55, 0.18)
        data = np.column_stack([wavelengths, x, y, z, d55, neutral])
        output = ROOT / "assets/formation"
        (ROOT / ".cache").mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ROOT / ".cache") as tmp:
            samples = Path(tmp) / "samples.csv"
            np.savetxt(samples, data, delimiter=",")
            stock = "kodak_gold_200"
            scores = evaluate(None, samples, [stock], output)[stock]["formation"]
            np.testing.assert_allclose(scores[0], 0, atol=1e-12)
            with self.assertRaisesRegex(ValueError, "reference illuminant T"):
                evaluate(None, samples, ["kodak_vision3_500t"], output)

            # A candidate from another stock revision must not silently score
            # against the current sensitivity, even if its illuminant matches.
            manifest = read(output / "provenance.json")
            manifest["source_sha256"][f"assets/materials/negative/{stock}.json"] = "0" * 64
            (Path(tmp) / "provenance.json").write_text(json.dumps(manifest))
            (Path(tmp) / "catalog.json.z").write_bytes((output / "catalog.json.z").read_bytes())
            with self.assertRaisesRegex(ValueError, "does not match"):
                evaluate(None, samples, [stock], Path(tmp))
