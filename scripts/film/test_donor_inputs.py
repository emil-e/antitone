"""Controls for chart registration and optical donor preparation without private sheets."""

from contextlib import redirect_stdout
from importlib.util import find_spec
from io import StringIO
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest


@unittest.skipUnless(find_spec("numpy") and find_spec("scipy"), "requires film fitting packages")
class DonorInputs(unittest.TestCase):
    def test_trace_registers_inverted_page_coordinates_and_split_dye_paths(self):
        import numpy as np
        from .donor_inputs import trace

        frame = (10, 10, 110, 110)
        line = ("l", (10.1, 110), (109.9, 10))
        # The still frame spans 400–700 nm. The endpoints round onto the frame.
        values = trace([{"items": [line]}], 0, frame, [400, 550, 700], still=True)
        np.testing.assert_allclose(values, [0, 1.25, 2.5])

        # Only the two selected segments belong to this dye. At t=1/2
        # the cubic lies 3/4 of the frame height above the bottom.
        arc = ("c", (10, 110), (10, 10), (60, 10), (60, 110))
        tail = ("l", (110, 10), (60, 110))
        drawings = [{"items": [line, arc]}, {"items": [tail, line]}]
        slices = [[0, 1, None], [1, 0, 1]]
        values = trace(drawings, slices, frame, [400, 500, 700, 800], still=False)
        np.testing.assert_array_equal(values, [-0.2, 1.3, 0.8, 1.8])

    def test_wrong_edition_rejected_before_interpreting_drawing_numbers(self):
        from .donor_inputs import SOURCES, extract
        from .materials import read

        source = read(SOURCES)["5219"]
        with TemporaryDirectory() as directory:
            path = Path(directory) / Path(source["url"]).name
            path.write_bytes(b"not the referenced sheet")
            with self.assertRaisesRegex(ValueError, "wrong PDF"):
                extract(path.parent, "5219", source)

    def test_external_rows_must_keep_source_columns_and_wavelengths(self):
        from .donor_inputs import SOURCES, observations
        from .materials import read

        source = read(SOURCES)["kodak_ektar_100"]
        record = {
            **source,
            "columns": ["nm", "minimum", "midscale"],
            "samples": [[nm, 0.25, 1.0] for nm in range(400, 686, 5)],
        }
        observations("kodak_ektar_100", source, record)
        for change in (
            {"pdf_sha256": "0" * 64},
            {"columns": ["nm", "midscale", "minimum"]},
            {"samples": record["samples"][::-1]},
            {"samples": [[400, float("nan"), 1.0], *record["samples"][1:]]},
        ):
            with self.assertRaises(ValueError):
                observations("kodak_ektar_100", source, record | change)

    def test_edited_records_keep_net_support_and_join_the_library_at_700_nm(self):
        import numpy as np
        from .donor_inputs import MEASUREMENTS, SOURCES, main
        from .materials import read, write_material
        from .optics import donors

        with TemporaryDirectory() as directory:
            root = Path(directory)
            for name, source in read(SOURCES).items():
                if "record" not in source:
                    continue
                if name == "5203":
                    source.update(read(MEASUREMENTS / "kodak_vision3_50d.json"))
                record = {key: source[key] for key in ("publication", "url", "pdf_sha256", "page")}
                start, end = source["range_nm"]
                grid = range(start, end + 1, 5)
                if name.startswith("kodak_"):
                    record["columns"] = ["nm", "minimum", "midscale"]
                    record["samples"] = [[w, 0.25, 1.0] for w in grid]
                else:
                    record["columns"] = ["nm", "cyan", "magenta", "yellow"]
                    record["samples"] = [
                        [
                            w,
                            1.0 if w >= 600 else 0,
                            1.0 if 500 <= w < 600 else 0,
                            1.0 if w < 500 else -0.01,
                        ]
                        for w in grid
                    ]
                write_material(root / source["record"], record)

            output = root / "packed"
            archive = output / "optics.npz"
            with redirect_stdout(StringIO()) as log:
                main(["--measurements", str(root), "--output", str(output)])
                self.assertEqual(len(list(donors(archive))), 24)
            self.assertRegex(log.getvalue(), r"optics\.npz \w+ changed")
            with np.load(archive) as bank:
                nm = np.arange(380, 781, 5)
                base, net, mask = bank["kodak_ektar_100"].T
                np.testing.assert_array_equal(base, 0.25)
                np.testing.assert_array_equal(net, 0.75)
                np.testing.assert_array_equal(mask, (400 <= nm) & (nm <= 685))
                dyes = read(MEASUREMENTS / "kodak_vision3_50d.json")["dyes"]
                np.testing.assert_array_equal(bank["5203"][nm == 700], dyes[-1:])
                np.testing.assert_array_equal(bank["5203"][nm == 705], [[1, 0, -0.01]])
                np.testing.assert_array_equal(bank["5203"][-1], [1, 0, -0.01])
