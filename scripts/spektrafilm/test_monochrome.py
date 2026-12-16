"""Source and component integrity without the scientific generation environment."""

import copy
import json
import math
from pathlib import Path, PureWindowsPath
import shutil
import tempfile
import unittest
from unittest.mock import patch
import zlib

from . import monochrome


class Monochrome(unittest.TestCase):
    def test_display_names_use_catalogue_capitalization_without_professional(self):
        for path in monochrome.SOURCES:
            with self.subTest(path=path):
                name = json.loads(path.read_text())["material"]["name"]
                self.assertNotEqual(name, name.upper())
                self.assertNotIn("professional", name.casefold())

    def test_reconstructed_curves_fit_retained_readings_and_reject_changed_density(self):
        for path in monochrome.SOURCES:
            with self.subTest(path=path):
                source = json.loads(path.read_text())
                audit = monochrome.audit_source(source)
                self.assertEqual(audit["constraints"], len(source["constraints"]))
                self.assertGreater(audit["constraints"], 100)
                self.assertLessEqual(
                    audit["max_density_outside_ink_interval"],
                    source["reading_uncertainty"]["density"],
                )
                changed = copy.deepcopy(source)
                reconstruction = changed["reconstruction"]
                if reconstruction["family"] == "tabulated":
                    for row in reconstruction["samples"]:
                        row[1] += 0.1
                elif reconstruction["family"] == "monotone-cubic-bspline":
                    controls = reconstruction["control_values"]
                    controls[1:-1] = [min(controls[-1], v + 0.1) for v in controls[1:-1]]
                else:
                    reconstruction["parameters"][0][1] *= 1.2
                with self.assertRaisesRegex(ValueError, "outside retained graph-reading allowance"):
                    monochrome.audit_source(changed)

    def test_invalid_curve_and_sensitivity_coordinates_are_rejected(self):
        source = next(
            json.loads(p.read_text())
            for p in monochrome.SOURCES
            if p.parent.parent.name == "negatives"
        )
        changed = copy.deepcopy(source)
        changed["reconstruction"]["samples"][10][0] = changed["reconstruction"]["samples"][9][0]
        with self.assertRaisesRegex(ValueError, "invalid characteristic"):
            monochrome.audit_source(changed)
        changed = copy.deepcopy(source)
        changed["sensitivity"]["samples"][0][1] = float("nan")
        with self.assertRaisesRegex(ValueError, "invalid spectral"):
            monochrome.audit_source(changed)
        monochrome.audit_source(source)

    def test_flat_source_segments_remain_exact_without_rounding_dips(self):
        for density in [0.17777777777777776, 1.869047619047619]:
            source = {
                "reconstruction": {"family": "tabulated", "samples": [[-1, density], [1, density]]}
            }
            for i in range(2049):
                self.assertEqual(monochrome.source_density(source, -1 + i / 1024), density)

    def test_cubic_spline_matches_bezier_polynomial_and_clamps_endpoints(self):
        reconstruction = {"intervals": 1, "control_values": [0.0, 0.2, 0.3, 2.0]}
        domain = [-2.0, 3.0]
        for t in [0.0, 0.125, 0.5, 0.75, 1.0]:
            expected = 3 * (1 - t) ** 2 * t * 0.2 + 3 * (1 - t) * t**2 * 0.3 + t**3 * 2
            self.assertAlmostEqual(
                monochrome.spline_density(reconstruction, domain, -2 + 5 * t), expected
            )
        self.assertEqual(monochrome.spline_density(reconstruction, domain, -100), 0.0)
        self.assertEqual(monochrome.spline_density(reconstruction, domain, 100), 2.0)
        # Interior knot values from the cubic basis weights, independent of de Boor.
        joined = {"intervals": 3, "control_values": [0.0, 0.0, 0.5, 1.0, 1.0, 2.0]}
        for t, expected in [(1 / 3, 11 / 24), (0.5, 47 / 64), (2 / 3, 11 / 12)]:
            self.assertAlmostEqual(monochrome.spline_density(joined, [0, 1], t), expected)
        for density in [0.17777777777777776, 1.869047619047619]:
            flat = {"intervals": 6, "control_values": [density] * 9}
            for i in range(2049):
                self.assertEqual(monochrome.spline_density(flat, [0, 1], i / 2048), density)

    def test_invalid_spline_controls_domains_and_trace_departures_are_rejected(self):
        source = next(
            json.loads(p.read_text())
            for p in monochrome.SOURCES
            if json.loads(p.read_text())["reconstruction"]["family"] == "monotone-cubic-bspline"
        )
        for field, value in [
            ("intervals", 0),
            ("intervals", 1.5),
            ("control_values", [0.0] * 4),
            ("control_values", [float("nan")] * len(source["reconstruction"]["control_values"])),
            ("control_values", list(reversed(source["reconstruction"]["control_values"]))),
        ]:
            with self.subTest(field=field, value=value):
                changed = copy.deepcopy(source)
                changed["reconstruction"][field] = value
                with self.assertRaisesRegex(ValueError, "invalid monotone characteristic spline"):
                    monochrome.audit_source(changed)
        changed = copy.deepcopy(source)
        changed["material"]["log_exposure_range"][0] = float("nan")
        with self.assertRaisesRegex(ValueError, "invalid monotone characteristic spline"):
            monochrome.audit_source(changed)
        monochrome.audit_source(source)

    def test_linear_and_log_sensitivity_are_distinct_and_no_source_spd_is_invented(self):
        linear = {
            "scale": "linear-relative",
            "samples": [[400, 0.2], [600, 1.0]],
            "source_illuminant_K": 2850,
        }
        logarithmic = {"scale": "log10-reciprocal-exposure", "samples": [[400, -1], [600, 1]]}
        self.assertAlmostEqual(monochrome.sensitivity_response(linear, 500), 0.6)
        self.assertAlmostEqual(monochrome.sensitivity_response(logarithmic, 500), 1.0)
        for source in [linear, logarithmic]:
            self.assertEqual(monochrome.sensitivity_response(source, 350), 0.0)
            self.assertEqual(monochrome.sensitivity_response(source, 650), 0.0)
        with self.assertRaisesRegex(ValueError, "unreviewed spectral-sensitivity scale"):
            monochrome.sensitivity_response({**linear, "scale": "unknown"}, 500)

    def test_ilford_graph_controls_and_published_processes_are_present(self):
        for prefix, minutes, toe, mid, high, blue in [
            ("ilford_fp4_plus_", 8, 0.1, 1.0, 1.9, 0.4),
            ("ilford_hp5_plus_", 6.5, 0.18, 1.1, 2.1, 0.7),
        ]:
            source = next(
                json.loads(p.read_text())
                for p in monochrome.SOURCES
                if json.loads(p.read_text())["material"]["id"].startswith(prefix)
            )
            with self.subTest(stock=prefix):
                self.assertEqual(source["conditions"]["development_s"], minutes * 60)
                self.assertEqual(source["conditions"]["dilution"], "1+31")
                self.assertEqual(source["sensitivity"]["scale"], "linear-relative")
                # Coarse readings from the published grids, independently of
                # the dense ink tracing and generated component tables.
                for h, expected in [(0.5, toe), (2.5, mid), (4.0, high)]:
                    self.assertAlmostEqual(
                        monochrome.source_density(source, h), expected, delta=0.05
                    )
                self.assertAlmostEqual(
                    monochrome.sensitivity_response(source["sensitivity"], 400), blue, delta=0.07
                )
                changed = copy.deepcopy(source)
                changed["sensitivity"]["samples"][10][1] = -0.1
                with self.assertRaisesRegex(ValueError, "invalid spectral-sensitivity"):
                    monochrome.audit_source(changed)

    def test_delta_and_tmax_400_curves_retain_the_plotted_process_and_spectral_scale(self):
        sources = {
            json.loads(p.read_text())["material"]["id"]: json.loads(p.read_text())
            for p in monochrome.SOURCES
        }
        # Coarse controls read from the original plots, not generated tables.
        for stock, developer, seconds, temperature, readings, sensitivity in [
            (
                "ilford_delta_100_id11_8m30s",
                "ILFORD ID-11",
                510,
                20,
                [(0.5, 0.08), (2, 0.32), (3, 1.0), (4, 1.8)],
                [(400, 0.65), (600, 0.85), (650, 0.08)],
            ),
            (
                "ilford_delta_400_id11_8m_24c",
                "ILFORD ID-11",
                480,
                24,
                [(0.5, 0.28), (2, 1.0), (3, 1.7), (4, 2.2)],
                [(400, 0.75), (600, 0.95), (650, 0.95)],
            ),
            (
                "kodak_tmax_400_d76_8m",
                "KODAK PROFESSIONAL D-76",
                480,
                20,
                [(-3, 0.25), (-2, 0.65), (-1, 1.3), (0, 1.95)],
                [(400, 2.9), (500, 2.75), (600, 2.8)],
            ),
        ]:
            source = sources[stock]
            with self.subTest(stock=stock):
                self.assertEqual(source["conditions"]["developer"], developer)
                self.assertEqual(source["conditions"]["dilution"], "stock")
                self.assertEqual(source["conditions"]["temperature_C"], temperature)
                self.assertEqual(source["conditions"]["development_s"], seconds)
                if temperature == 24:
                    self.assertRegex(source["material"]["name"], r"\b24\s*°?\s*C\b")
                for exposure, density in readings:
                    self.assertAlmostEqual(
                        monochrome.source_density(source, exposure), density, delta=0.08
                    )
                logarithmic = stock.startswith("kodak_")
                self.assertEqual(
                    source["sensitivity"]["scale"],
                    "log10-reciprocal-exposure" if logarithmic else "linear-relative",
                )
                for wavelength, expected in sensitivity:
                    response = monochrome.sensitivity_response(source["sensitivity"], wavelength)
                    ordinate = math.log10(response) if logarithmic else response
                    self.assertAlmostEqual(ordinate, expected, delta=0.12 if logarithmic else 0.08)

    def test_fb_classic_uses_the_filter_two_curve_and_its_plotted_development(self):
        source = json.loads(
            (
                monochrome.ROOT / "assets/papers/ilford-multigrade-fb-classic-filter-2/source.json"
            ).read_text()
        )
        self.assertEqual(source["conditions"]["filter"], "ILFORD MULTIGRADE 2")
        self.assertEqual(source["conditions"]["developer"], "ILFORD MULTIGRADE")
        self.assertEqual(source["conditions"]["dilution"], "1+9")
        self.assertEqual(source["conditions"]["temperature_C"], 20)
        self.assertEqual(source["conditions"]["development_s"], 120)
        # The cyan stroke's separate toe fragments lie on the zero-density baseline.
        baseline = source["constraints"][0]
        self.assertAlmostEqual(baseline["log_exposure"], 0.0)
        self.assertAlmostEqual(baseline["coverage_intervals"][0][0], 0.0, delta=0.005)
        family = [
            p
            for p in monochrome.ordered_sources()["paper"]
            if p["medium"]["id"] == source["medium"]["id"]
        ]
        self.assertEqual(len(family), 7)
        base = sum(p["constraints"][0]["coverage_intervals"][0][0] for p in family) / len(family)
        for paper in family:
            self.assertAlmostEqual(monochrome.source_density(paper, 0), base)
        self.assertAlmostEqual(monochrome.source_density(source, 0.05), base, delta=0.005)
        # Published cyan2 differs from adjacent green1/red3 at mid exposure.
        for exposure, density in [(0.5, 0.2), (1.0, 1.25), (1.5, 2.06), (2.0, 2.08)]:
            self.assertAlmostEqual(monochrome.source_density(source, exposure), density, delta=0.06)

    def test_filter_endpoints_and_grade_two_match_published_midtone_slopes(self):
        # Approximate D=0.5 to 1.5 secants from the charts, not ISO range targets.
        expected = {
            "ilford_multigrade_rc_deluxe": {"00": 1.2, "2": 2.5, "5": 4.7},
            "ilford_multigrade_fb_classic": {"00": 1.1, "2": 2.5, "5": 4.7},
            "foma_fomabrom_variant_glossy": {"0": 1.2, "2": 1.6, "5": 2.3},
            "foma_fomaspeed_variant_glossy": {"0": 1.2, "2": 1.6, "5": 2.3},
        }

        def exposure(paper, d):
            low, high = paper["material"]["log_exposure_range"]
            for _ in range(32):
                mid = (low + high) / 2
                if monochrome.source_density(paper, mid) < d:
                    low = mid
                else:
                    high = mid
            return low

        for paper in monochrome.ordered_sources()["paper"]:
            medium = paper["medium"]
            slope = expected[medium["id"]].pop(medium["filter"], None)
            if slope is not None:
                measured = 1 / (exposure(paper, 1.5) - exposure(paper, 0.5))
                self.assertAlmostEqual(measured, slope, delta=0.2, msg=medium)
        self.assertFalse(any(expected.values()))

    def test_every_fixture_reflectance_is_one_total_neutral_density(self):
        fixture = json.loads(zlib.decompress(monochrome.FIXTURE.read_bytes()))
        sources = [json.loads(path.read_text()) for path in monochrome.SOURCES]
        papers = {s["material"]["id"] for s in sources if s["material"].get("kind") != "negative"}
        negatives = {
            s["material"]["id"] for s in sources if s["material"].get("kind") == "negative"
        }
        expected = {(n, p) for n in [None, *negatives] for p in papers}
        self.assertEqual({(c["negative"], c["paper"]) for c in fixture["cases"]}, expected)
        self.assertEqual(len(fixture["cases"]), len(expected))
        for case in fixture["cases"]:
            self.assertEqual(len(fixture["inputs"]), len(case["density"]))
            self.assertEqual(len(case["density"]), len(case["reflection_y"]))
            self.assertGreater(max(case["density"]) - min(case["density"]), 0.5)
            gray = fixture["inputs"].index([0.18] * 3)
            for channel in case["encoded"][gray]:
                self.assertAlmostEqual(2 ** (17.52 * channel - 9.72), 0.18, places=12)
            for channel in case["reference_rgb"][gray]:
                self.assertAlmostEqual(channel, 0.1, delta=3e-6)
            for density, reflection in zip(case["density"], case["reflection_y"]):
                self.assertTrue(math.isfinite(reflection))
                self.assertLess(abs(reflection - 10 ** (-density)), 1e-12)

    def test_current_components_index_and_fixture_bind_all_source_producers(self):
        monochrome.check(monochrome.ASSETS)

    def test_provenance_keys_accept_windows_producer_paths(self):
        key = "scripts/spektrafilm/monochrome.py"
        root = PureWindowsPath("C:/checkout")
        producer = root / key
        provenance = json.loads((monochrome.ASSETS / "provenance.json").read_text())
        source_sha = monochrome.sha
        with (
            patch.object(monochrome, "ROOT", root),
            patch.object(monochrome, "PRODUCERS", [producer]),
            patch.object(
                monochrome,
                "sha",
                side_effect=lambda path: (
                    provenance["inputs"][key] if path == producer else source_sha(path)
                ),
            ),
        ):
            monochrome.check(monochrome.ASSETS)

    def test_corruption_stale_producers_and_environment_changes_are_rejected(self):
        (monochrome.ROOT / ".cache").mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(
            prefix="monochrome-test-", dir=monochrome.ROOT / ".cache"
        ) as temporary:
            folder = Path(temporary)
            for name in ["provenance.json", "components.json.z", "spectral.f32.z", "index.json"]:
                shutil.copyfile(monochrome.ASSETS / name, folder / name)
            shutil.copyfile(monochrome.FIXTURE, folder / "conformance.json.z")
            monochrome.check(folder)
            for name in ["components.json.z", "spectral.f32.z", "index.json"]:
                original = (folder / name).read_bytes()
                (folder / name).write_bytes(original[:-1] + bytes([original[-1] ^ 1]))
                with self.assertRaisesRegex(ValueError, "paper output changed"):
                    monochrome.check(folder)
                (folder / name).write_bytes(original)
                monochrome.check(folder)
            provenance = json.loads((folder / "provenance.json").read_text())
            for section, key, pattern in [
                *[
                    (
                        "inputs",
                        path.relative_to(monochrome.ROOT).as_posix(),
                        "paper producer changed",
                    )
                    for path in monochrome.SOURCES
                ],
                ("dependencies", "numpy", "paper dependencies differ"),
                ("outputs", "conformance.json.z", "paper output changed"),
            ]:
                with self.subTest(section=section, key=key):
                    changed = copy.deepcopy(provenance)
                    changed[section][key] = "changed"
                    (folder / "provenance.json").write_text(json.dumps(changed))
                    with self.assertRaisesRegex(ValueError, pattern):
                        monochrome.check(folder)
                    (folder / "provenance.json").write_text(json.dumps(provenance))
                    monochrome.check(folder)


if __name__ == "__main__":
    unittest.main()
