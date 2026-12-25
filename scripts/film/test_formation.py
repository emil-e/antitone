"""Controls for the shipped projections, independent of external source files."""

from hashlib import sha256
from importlib.util import find_spec
import json
from pathlib import Path
import unittest
import zlib

ROOT = Path(__file__).resolve().parents[2]
PACKED = ROOT / "assets/formation"


class Formation(unittest.TestCase):
    def test_components_and_producers_match_recorded_digests(self):
        manifest = json.loads((PACKED / "provenance.json").read_bytes())
        for directory, field in [(ROOT, "source_sha256"), (PACKED, "files")]:
            for path, digest in manifest[field].items():
                with self.subTest(path=path):
                    self.assertEqual(sha256((directory / path).read_bytes()).hexdigest(), digest)

    def test_each_material_credits_its_profile_or_publication(self):
        directory = ROOT / "assets/spektrafilm"
        source = json.loads(zlib.decompress((directory / "catalog.json.z").read_bytes()))
        manifest = json.loads((PACKED / "provenance.json").read_bytes())
        self.assertEqual(manifest["spektrafilm_revision"], source["revision"])
        for family in ("negative", "paper"):
            origins = manifest["materials"][family]
            self.assertEqual(set(origins), {entry["id"] for entry in source[family]})
            for material, origin in origins.items():
                with self.subTest(material=material):
                    filename = material + ".json"
                    trace = directory / "sources" / filename
                    if trace.exists():
                        readings = json.loads(trace.read_bytes())
                        self.assertIn(readings["publication"], origin["antitone_reconstruction"])
                        self.assertIn(readings["url"], origin["antitone_reconstruction"])
                    else:
                        self.assertEqual(
                            origin["spektrafilm_profile_sha256"],
                            source["source_profile_sha256"][filename],
                        )

    def test_runtime_keeps_source_curves_and_receiver_calibration(self):
        def read(directory):
            return json.loads(zlib.decompress((directory / "catalog.json.z").read_bytes()))

        source = read(ROOT / "assets/spektrafilm")
        runtime = read(PACKED)
        for key in ["revision", "spectra_size", "wavelengths", "paper", "pairs"]:
            self.assertEqual(source[key], runtime[key], key)
        for f, packed in zip(source["negative"], runtime["negative"], strict=True):
            for key in (
                "id",
                "matrix",
                "log_exposure",
                "density_curves",
                "dyes",
                "base",
                "support",
            ):
                self.assertEqual(f[key], packed[key], (f["id"], key))
            path = PACKED / packed["exposure_file"]
            self.assertEqual(
                len(zlib.decompress(path.read_bytes())), runtime["spectra_size"] ** 2 * 12
            )


@unittest.skipUnless(
    find_spec("numpy") and find_spec("scipy"), "requires film authoring environment"
)
class Reconstruction(unittest.TestCase):
    def test_metameric_priors_preserve_their_differences_at_identical_xyz(self):
        import numpy as np
        from .reconstruction import match

        # Four bands: the last has exactly the response of the first three combined.
        observer = np.vstack([np.eye(3), np.ones(3)])
        target = np.array([[1.0, 2.0, 3.0], [1.0, 2.0, 3.0]])
        guesses = np.array([[2.0, 2.0, 2.0, 0.01], [1.0, 1.0, 1.0, 5.0]])
        light = match(target, guesses, observer)
        np.testing.assert_allclose(light @ observer, target, atol=1e-10, rtol=0)
        self.assertTrue((light > 0).all())
        self.assertGreater(light[1, 3], light[0, 3] + 0.5)

    def test_gamut_mapping_fixes_the_interior_and_compresses_on_the_same_ray(self):
        import numpy as np
        from .reconstruction import map_gamut

        waves = np.arange(380, 781, 5)[:, None]
        observer = np.exp(-0.5 * ((waves - [620, 530, 440]) / 35) ** 2)
        white = np.ones(3) / 3
        distance = np.array([0, 0.01, 0.02, 0.4, 0.5])
        direction = np.array([1.0, -0.5, -0.5])
        nodes = white + distance[:, None] * direction
        mapped = map_gamut(nodes, white[:2], observer)
        np.testing.assert_array_equal(mapped[:3], nodes[:3])
        np.testing.assert_allclose(mapped.sum(1), 1)
        np.testing.assert_allclose(mapped[:, 1], mapped[:, 2])
        self.assertTrue((np.diff(mapped[:, 0]) > 0).all())
        self.assertLess(mapped[-1, 0], nodes[-1, 0])

    def test_interpolated_tables_are_positive_even_with_negative_mitchell_weights(self):
        import numpy as np
        from .spectra import mitchell

        # A tensor cubic is inside the convex hull of its Bernstein controls.
        # Check the whole cell, including the reflected border, not just knots.
        u = np.arange(4) / 3
        bernstein = np.stack([(1 - u) ** 3, 3 * u * (1 - u) ** 2, 3 * u**2 * (1 - u), u**3], 1)
        weights = [[mitchell(p - i) for i in (-1, 0, 1, 2)] for p in u]
        basis = np.linalg.solve(bernstein, weights)
        for path in PACKED.glob("*.f32.z"):
            v = np.frombuffer(zlib.decompress(path.read_bytes()), "<f4").reshape(192, 192, 3)
            padded = np.pad(v, ((1, 1), (1, 1), (0, 0)), mode="reflect")
            cells = np.lib.stride_tricks.sliding_window_view(padded, (4, 4), axis=(0, 1))
            controls = np.einsum("ui,vj,xyzij->xyuvz", basis, basis, cells, optimize=True)
            self.assertTrue(np.all(controls > 0), path.name)
