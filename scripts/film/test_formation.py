"""Controls for the shipped projections, independent of external source files."""

from hashlib import sha256
from importlib.util import find_spec
import json
from pathlib import Path
import shutil
import tempfile
import unittest
import zlib

from .materials import LIBRARY, ROOT, read, write_material

PACKED = ROOT / "assets/formation"
CHART_STOCKS = {"kodak_gold_200", "kodak_portra_400"}


def unpack(folder):
    return json.loads(zlib.decompress((folder / "catalog.json.z").read_bytes()))


class Formation(unittest.TestCase):
    def test_components_and_producers_match_recorded_digests(self):
        manifest = json.loads((PACKED / "provenance.json").read_bytes())
        for directory, field in [(ROOT, "source_sha256"), (PACKED, "files")]:
            for path, digest in manifest[field].items():
                with self.subTest(path=path):
                    self.assertEqual(sha256((directory / path).read_bytes()).hexdigest(), digest)

    def test_catalogue_records_survive_packing_in_selection_order(self):
        catalogue = read(LIBRARY / "catalogue.json")
        labels = read(PACKED / "selection.json")
        manifest = read(PACKED / "provenance.json")
        runtime = unpack(PACKED)
        revision = runtime.pop("revision")
        products = {
            p.name: sha256(p.read_bytes()).hexdigest()
            for p in PACKED.glob("*.z")
            if p.name != "catalog.json.z"
        }
        products["catalogue"] = sha256(
            json.dumps(runtime, separators=(",", ":")).encode()
        ).hexdigest()
        identity = json.dumps([manifest["source_sha256"], products], sort_keys=True).encode()
        self.assertEqual(revision, sha256(identity).hexdigest()[:40])
        self.assertEqual(revision, labels["revision"])
        self.assertEqual(revision, manifest["revision"])
        self.assertEqual(manifest["sources"], catalogue["sources"])
        pairs = []
        for family in ("negative", "paper"):
            self.assertEqual(catalogue[family], [p["id"] for p in runtime[family]])
            for item, label in zip(runtime[family], labels[family], strict=True):
                key = item["id"]
                record = read(LIBRARY / family / (key + ".json"))
                self.assertEqual(
                    label, {"id": key, "name": record["name"], "credit": record["credit"]}
                )
                self.assertEqual(manifest["materials"][family][key], record["origin"])
                self.assertEqual(item["name"], record["name"])
                calibration = record["calibration"]
                for field in ("log_exposure", "density_curves"):
                    self.assertEqual(item[field], record["response"][field])
                if family == "negative":
                    for field in ("dyes", "base", "support"):
                        self.assertEqual(item[field], record["response"][field])
                    path = PACKED / item["exposure_file"]
                    self.assertEqual(
                        len(zlib.decompress(path.read_bytes())), runtime["spectra_size"] ** 2 * 12
                    )
                    for medium in catalogue["paper"]:
                        pairs.append((key, medium))
                else:
                    self.assertEqual(item["calibration"]["dye_scale"], calibration["dye_scale"])
                    path = PACKED / item["scanner_file"]
                    self.assertEqual(
                        len(zlib.decompress(path.read_bytes())), runtime["scanner_size"] ** 3 * 12
                    )
        pairs.extend((None, medium) for medium in catalogue["paper"])
        self.assertCountEqual([(p["negative"], p["paper"]) for p in runtime["pairs"]], pairs)

    def test_edition_labels_identify_the_data_sheets_without_changing_project_ids(self):
        labels = read(PACKED / "selection.json")
        names = {p["id"]: p["name"] for family in ("negative", "paper") for p in labels[family]}
        self.assertEqual(names["fujifilm_xtra_400"], "Fujifilm Superia X-TRA 400 (X01+)")
        self.assertEqual(names["kodak_ektacolor_edge"], "Kodak Ektacolor Edge 7")
        self.assertEqual(names["kodak_ultra_endura"], "Kodak Professional Ultra Endura HD")

    def test_attribution_retains_supplied_notices_profile_hashes_and_publications(self):
        directory = ROOT / "assets/spektrafilm"
        source = unpack(directory)
        manifest = read(PACKED / "provenance.json")
        credit = manifest["sources"]["spektrafilm"]
        self.assertEqual(credit["revision"], source["revision"])
        self.assertEqual(
            credit["export_sha256"],
            sha256((directory / "provenance.json").read_bytes()).hexdigest(),
        )
        self.assertIn("Copyright (c) 2026 Andrea Volpato", credit["copyright"])
        self.assertIn("CC BY-SA 4.0", credit["license"])
        self.assertIn("https://github.com/andreavolpato/spektrafilm", credit["license"])
        self.assertIn("Paulo Cunha Martins", manifest["projection"]["credit"])
        self.assertIn("CC BY-SA 4.0", manifest["projection"]["licence"])
        for entries in manifest["materials"].values():
            for key, origin in entries.items():
                with self.subTest(material=key):
                    filename = key + ".json"
                    trace = directory / "sources" / filename
                    if key in CHART_STOCKS:
                        chart = read(LIBRARY / "measurements" / filename)
                        for field in ("characteristic", "sensitivity", "base"):
                            self.assertIn(chart["publication"], origin[field])
                            self.assertIn(chart["url"], origin[field])
                        if key == "kodak_gold_200":
                            self.assertIn("H-1-5203t", origin["dyes"]["source"])
                            self.assertEqual(origin["registration"], "printed")
                        else:
                            self.assertEqual(origin["registration"], "midscale")
                            self.assertEqual(
                                origin["dyes"]["spektrafilm_profile_sha256"],
                                source["source_profile_sha256"][filename],
                            )
                    elif trace.exists():
                        readings = read(trace)
                        self.assertIn(readings["publication"], origin["antitone_reconstruction"])
                        self.assertIn(readings["url"], origin["antitone_reconstruction"])
                    elif filename in source["source_profile_sha256"]:
                        self.assertEqual(
                            origin["spektrafilm_profile_sha256"],
                            source["source_profile_sha256"][filename],
                        )

    @unittest.skipUnless(
        all(find_spec(name) for name in ("numpy", "scipy", "colour", "PyOpenColorIO")),
        "requires the numerical film authoring environment",
    )
    def test_compiler_generates_tables_from_edited_records_without_source_profiles(self):
        from .formation import generate

        # No source export, previous tables, measurements or grey targets.
        (ROOT / ".cache").mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ROOT / ".cache") as tmp:
            directory = Path(tmp)
            for name in ("negative", "paper"):
                (directory / name).mkdir()
            shutil.copytree(LIBRARY / "illumination", directory / "illumination")
            shutil.copyfile(LIBRARY / "enlarger.json", directory / "enlarger.json")
            medium = "test_medium"
            key = "test_negative"
            stock = read(LIBRARY / "negative/kodak_gold_200.json")
            stock["name"] = "Test negative"
            stock["origin"] = {"publication": "Test chart"}
            stock["response"]["density_curves"][50][1] += 0.003
            stock["response"]["sensitivity"][15][0] += 1
            path = directory / "negative" / (key + ".json")
            write_material(path, stock)
            catalogue = read(LIBRARY / "catalogue.json")
            catalogue.update(negative=[key], paper=[medium], sources={})
            (directory / "catalogue.json").write_text(json.dumps(catalogue))
            paper = read(LIBRARY / "paper/kodak_2383.json")
            paper["response"]["viewing_illuminant"] = "D50"
            medium_path = directory / "paper" / (medium + ".json")
            write_material(medium_path, paper)
            output = directory / "packed"
            generate(output, directory)
            packed = unpack(output)
            (film,) = packed["negative"]
            pair, reference = packed["pairs"]
            self.assertEqual((reference["negative"], reference["paper"]), (None, medium))
            self.assertEqual(film["id"], key)
            self.assertEqual(film["density_curves"][50], stock["response"]["density_curves"][50])
            self.assertEqual((pair["negative"], pair["paper"]), (key, medium))
            self.assertGreater(pair["print_exposure"], 0)
            for generated, original in (
                (film["exposure_file"], "kodak_gold_200.f32.z"),
                (packed["paper"][0]["scanner_file"], "kodak_2383-scan.cct.z"),
            ):
                candidate = zlib.decompress((output / generated).read_bytes())
                installed = zlib.decompress((PACKED / original).read_bytes())
                self.assertEqual(len(candidate), len(installed))
                self.assertNotEqual(candidate, installed)

            # A dark layer cannot be balanced. Never publish a partial catalogue.
            for row in paper["response"]["sensitivity"]:
                row[1] = 0.0
            write_material(medium_path, paper)
            with self.assertRaisesRegex(ValueError, f"{key} / {medium}"):
                generate(directory / "invalid", directory)
            self.assertFalse((directory / "invalid").exists())

    def test_duplicate_material_properties_are_not_silently_overwritten(self):
        (ROOT / ".cache").mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=ROOT / ".cache") as tmp:
            path = Path(tmp) / "film.json"
            path.write_text('{"response": {"base": [], "base": []}}')
            with self.assertRaisesRegex(ValueError, "duplicate"):
                read(path)


@unittest.skipUnless(
    find_spec("numpy") and find_spec("scipy"), "requires film authoring environment"
)
class Reconstruction(unittest.TestCase):
    def test_chart_authoring_matches_measured_neutrals(self):
        import numpy as np
        from .negative_response import (
            VISIBLE,
            donor_basis,
            negative_response,
            neutral_spectra,
        )

        source = unpack(ROOT / "assets/spektrafilm")
        for key in CHART_STOCKS:
            chart = read(LIBRARY / "measurements" / (key + ".json"))
            minimum, midscale = neutral_spectra(chart)
            if key == "kodak_gold_200":
                donor = read(LIBRARY / "measurements/kodak_vision3_50d.json")
                dyes = donor_basis(donor, midscale - minimum, [680, 540, 450])
                registration = "printed"
            else:
                donor = next(f for f in source["negative"] if f["id"] == key)
                dyes = np.asarray(donor["dyes"]) * VISIBLE[:, None]
                registration = "midscale"
            response = negative_response(chart, registration, minimum, midscale, dyes)
            np.testing.assert_array_equal(np.asarray(response["base"])[VISIBLE], minimum)
            axis = response["log_exposure"]
            curves = np.asarray(response["density_curves"])
            self.assertTrue((np.diff(curves, axis=0) >= 0).all())
            if registration == "midscale":
                # E-4050 midscale meets all three characteristic curves at their mean crossing.
                h = np.mean([-1.25436, -1.15954, -1.34037]) - chart["reference_log_h"]
                amounts = [np.interp(h, axis, c) for c in curves.T]
                from .densitometry import density_weights, read_density

                weights = density_weights(np.arange(400, 701, 5), "M")
                np.testing.assert_allclose(
                    read_density(minimum + dyes[VISIBLE] @ amounts, weights),
                    read_density(midscale, weights),
                    atol=1e-5,
                )

    def test_status_m_reconstructions_predict_intermediate_chart_readings(self):
        import numpy as np
        from .densitometry import density_weights

        weights = density_weights(np.arange(400, 701, 5), "M")
        runtime = json.loads(zlib.decompress((PACKED / "catalog.json.z").read_bytes()))
        for key in CHART_STOCKS:
            film = next(n for n in runtime["negative"] if n["id"] == key)
            chart = json.loads((LIBRARY / "measurements" / (key + ".json")).read_bytes())
            axis = film["log_exposure"]
            curves = np.asarray(film["density_curves"])
            self.assertTrue((np.diff(curves, axis=0) >= 0).all())
            self.assertTrue((curves[0] == 0).all())
            support = np.array(film["support"])
            np.testing.assert_array_equal(np.flatnonzero(support), np.arange(4, 65))
            dyes = np.asarray(film["dyes"])[support]
            base = np.asarray(film["base"])[support]
            minimum, midscale = np.asarray(chart["neutral"]).T
            np.testing.assert_array_equal(base, minimum)

            def status(log_h):
                amounts = np.stack([np.interp(log_h, axis, c) for c in curves.T], axis=-1)
                return -np.log10(10 ** -(base + amounts @ dyes.T) @ weights.T)

            if key == "kodak_gold_200":
                # Unit density at red, green and blue in the chosen coordinates.
                np.testing.assert_allclose(dyes[[56, 28, 10]], np.eye(3), atol=1e-14)
                np.testing.assert_allclose(dyes @ (midscale - base)[[56, 28, 10]], midscale - base)
                shifts = np.zeros(3)
                reference = -1.14
            else:
                # Read off E-4050 at the Status M densities of the midscale spectrum.
                crossings = np.array([-1.25436, -1.15954, -1.34037])
                shifts = crossings - crossings.mean()
                reference = -1.44
                target = -np.log10(10**-midscale @ weights.T)
                np.testing.assert_allclose(status(crossings.mean() - reference), target, atol=1e-5)

            readings = np.asarray(chart["status_m"])
            x = chart["start_log_h"] + np.arange(len(readings)) / 100
            for i, shift in enumerate(shifts):
                # Test between knots within the registered exposure range.
                log_h = x - reference - shift
                interior = (log_h >= axis[1]) & (log_h <= axis[len(readings[::5])])
                if key == "kodak_gold_200" and i == 2:
                    # Monotone regression pools the blue toe through log H −2.54.
                    # Its residual should change sign rather than follow a running maximum.
                    toe = x < -2.49
                    error = status(log_h[toe])[:, i] - readings[toe, i]
                    self.assertLess(abs(error).max(), 0.019)
                    self.assertLess(error.min(), -0.01)
                    self.assertGreater(error.max(), 0.01)
                    interior &= ~toe
                predicted = status(log_h[interior])[:, i]
                np.testing.assert_allclose(predicted, readings[interior, i], atol=0.001, rtol=0)

    def test_rejects_repeated_anchors_and_unreachable_midscale(self):
        import numpy as np
        from .negative_response import align_midscale, donor_basis

        directory = LIBRARY / "measurements"
        donor = json.loads((directory / "kodak_vision3_50d.json").read_bytes())
        gold = json.loads((directory / "kodak_gold_200.json").read_bytes())
        minimum, midscale = np.asarray(gold["neutral"]).T
        with self.assertRaisesRegex(ValueError, "independent"):
            donor_basis(donor, midscale - minimum, [680, 540, 540])
        with self.assertRaisesRegex(ValueError, "crossing"):
            align_midscale(np.arange(20), np.arange(60).reshape(20, 3), [5, 6, 70])

    def test_all_pairs_use_physical_filtration_of_the_same_enlarger(self):
        import numpy as np

        printer = read(LIBRARY / "enlarger.json")
        filters = np.asarray(printer["filters"])
        lamp = np.asarray(printer["lamp"])
        settings = read(PACKED / "provenance.json")["filtration_cc"]
        sensitivities = {
            path.stem: read(path)["response"]["sensitivity"]
            for path in (LIBRARY / "paper").glob("*.json")
        }
        for pair in unpack(PACKED)["pairs"]:
            name, paper = pair["negative"], pair["paper"]
            with self.subTest(stock=name, paper=paper):
                cc = np.asarray(settings[paper][name or "<reference>"])
                self.assertEqual(cc.min(), 0)
                self.assertLessEqual(cc.max(), 300)
                # The uncovered part transmits the full spectrum; the rest
                # transmits through the filter. All layers see the same lamp.
                clear = 10 ** (-cc / 100)
                light = lamp * np.prod(clear + (1 - clear) * filters, axis=1)
                expected = light[:, None] * sensitivities[paper]
                np.testing.assert_allclose(pair["weights"], expected, rtol=1e-12)

    def test_enlarger_solves_known_exposures_and_rejects_an_unreachable_colour(self):
        import numpy as np
        from .printing import Enlarger

        # Three disjoint bands. Each filter attenuates only its matching layer.
        bands = np.repeat(np.eye(3), 27, axis=0)
        enlarger = Enlarger({"lamp": np.ones(81), "filters": 1 - bands})
        transmission = np.ones(81)
        for loss in ([0, 0, 0], [1, 0, 0], [1, 2, 0], [0, 1, 2], [2, 0, 1], [0, 3, 0]):
            with self.subTest(loss=loss):
                flux = 27 * 10.0 ** -np.array(loss)
                target = np.log10(2 * (flux + 1e-10) + 1e-10)
                cc, _, time = enlarger.balance(transmission, bands, target)
                np.testing.assert_allclose(cc, np.array(loss) * 100, atol=1e-7, rtol=0)
                self.assertAlmostEqual(time, 2, places=8)
        with self.assertRaisesRegex(ValueError, "cannot reach"):
            enlarger.balance(transmission, np.ones_like(bands), np.array([0, 1, 0]))
        with self.assertRaisesRegex(ValueError, "cannot reach"):
            enlarger.balance(transmission, bands, np.array([0, -3.1, 0]))
        # At exactly 300 CC, compensating the light floors would require
        # more filtration than the enlarger provides.
        with self.assertRaisesRegex(ValueError, "cannot reach"):
            enlarger.balance(transmission, bands / 27, np.log10(2) - np.array([0, 3, 0]))
        with self.assertRaisesRegex(ValueError, "exposure floor"):
            enlarger.balance(transmission, bands, np.array([-11.0] * 3))

        # Inside the range, the same correction is small but attainable.
        target = np.log10(2) - np.array([0, 2.5, 0])
        cc, weights, time = enlarger.balance(transmission, bands / 27, target)
        self.assertGreater(cc[1], 250)
        native = np.log10((transmission @ weights + 1e-10) * time + 1e-10)
        np.testing.assert_allclose(native, target, atol=1e-11, rtol=0)

    def test_invalid_negative_support_cannot_broadcast_across_the_spectrum(self):
        import numpy as np
        from .printing import grey_transmission

        film = unpack(PACKED)["negative"][0]
        film["support"] = [True]
        with self.assertRaisesRegex(ValueError, film["id"]):
            grey_transmission(film, np.ones((4, 4, 3)))

    def test_gold_sensitivity_keeps_both_sides_of_the_red_trace_break(self):
        import numpy as np

        gold = read(LIBRARY / "negative/kodak_gold_200.json")
        sensitivity = np.asarray(gold["response"]["sensitivity"])
        np.testing.assert_array_equal(380 + sensitivity.argmax(0) * 5, [655, 550, 470])
        self.assertTrue((sensitivity[[18, 22], 0] > 0).all())
        self.assertTrue((sensitivity[19:22, 0] == 0).all())
        self.assertTrue((sensitivity[19:22, 1:] > 0).all())

    def test_2393_fit_predicts_the_withheld_shoulder_in_status_a(self):
        import numpy as np
        from .densitometry import density_weights
        from .print_response import fit_dye_scale

        paper = read(LIBRARY / "paper/kodak_2393.json")
        chart = json.loads((LIBRARY / "measurements/kodak_2393.json").read_bytes())
        samples = np.asarray(chart["samples"])
        low = samples[:, 0] < 1.5
        self.assertEqual(
            fit_dye_scale(paper["response"], samples), paper["calibration"]["dye_scale"]
        )
        scale = fit_dye_scale(paper["response"], samples[low])
        # Independently register the chart at the green midscale crossing.
        axis = np.asarray(paper["response"]["log_exposure"])
        curves = np.asarray(paper["response"]["density_curves"]) * scale
        base = np.asarray(paper["response"]["base"], dtype=float)
        dyes = np.asarray(paper["response"]["dyes"], dtype=float)
        support = np.isfinite(dyes).all(axis=1)
        weights = density_weights(np.arange(380, 781, 5)[support], "A")

        def status(amounts):
            spectrum = base[support] + amounts @ dyes[support].T
            return -np.log10(10**-spectrum @ weights.T)

        origin = np.interp(2, status(curves)[:, 1], axis) - np.interp(
            2, samples[low, 2], samples[low, 0]
        )
        amounts = np.column_stack([np.interp(samples[~low, 0] + origin, axis, c) for c in curves.T])
        np.testing.assert_allclose(status(amounts), samples[~low, 1:], atol=0.035, rtol=0)

    def test_2393_print_timing_preserves_grey_in_the_fitted_dye_basis(self):
        import numpy as np

        data = json.loads(zlib.decompress((PACKED / "catalog.json.z").read_bytes()))
        paper = next(p for p in data["paper"] if p["id"] == "kodak_2393")
        response = paper["calibration"]
        for h, curve, offset, gain in zip(
            paper["positive_gray_logH"],
            np.asarray(paper["density_curves"]).T,
            response["log_h_offset"],
            response["dye_scale"],
            strict=True,
        ):
            old = np.interp(h, paper["log_exposure"], curve)
            fitted = np.interp(h + offset, paper["log_exposure"], curve) * gain
            self.assertAlmostEqual(old, fitted, places=12)

    def test_portra_400_uses_the_wavelength_axis_of_kodak_e4050(self):
        import numpy as np

        portra = read(LIBRARY / "negative/kodak_portra_400.json")
        response = np.asarray(portra["response"]["sensitivity"])

        # Independent readings from E-4050 (September 2010), p. 5. The steep
        # flanks discriminate a one-bin shift even where the peaks are broad.
        wavelengths = np.arange(380, 781, 5)
        np.testing.assert_array_equal(wavelengths[response.argmax(0)], [650, 550, 405])
        for channel, (nm, log_s) in enumerate([(665, 2.17), (585, 1.92), (480, 2.32)]):
            value = response[(nm - 380) // 5, channel]
            self.assertAlmostEqual(np.log10(value), log_s, delta=0.02)
        self.assertTrue((response[wavelengths > 680] == 0).all())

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
        for name in {film["exposure_file"] for film in unpack(PACKED)["negative"]}:
            path = PACKED / name
            v = np.frombuffer(zlib.decompress(path.read_bytes()), "<f4").reshape(192, 192, 3)
            padded = np.pad(v, ((1, 1), (1, 1), (0, 0)), mode="reflect")
            cells = np.lib.stride_tricks.sliding_window_view(padded, (4, 4), axis=(0, 1))
            controls = np.einsum("ui,vj,xyzij->xyuvz", basis, basis, cells, optimize=True)
            self.assertTrue(np.all(controls > 0), path.name)
