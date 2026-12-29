import hashlib
import importlib.util
import json
from pathlib import Path
import plistlib
import subprocess
import shutil
import sys
import tempfile
import unittest
import zipfile
from unittest.mock import patch

from dng_notices import SDK_NOTICES, copy_dng_notices
from rust_notices import collect_rust_notices

SPEC = importlib.util.spec_from_file_location(
    "package_macos", Path(__file__).with_name("package-macos.py")
)
packager = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(packager)


class RuntimePaths(unittest.TestCase):
    def test_dependency_names_keep_spaces_but_not_otool_annotations(self):
        output = """Antitone.app/Contents/MacOS/antitone:
    @rpath/libomp.dylib (compatibility version 5.0.0, current version 5.0.0)
    /a checkout/native/libOther.dylib (compatibility version 0.0.0, current version 0.0.0)
"""
        self.assertEqual(
            packager.dependencies(output),
            ["@rpath/libomp.dylib", "/a checkout/native/libOther.dylib"],
        )

    def test_rpath_extraction_ignores_other_load_commands(self):
        output = """Load command 0
          cmd LC_RPATH
      cmdsize 48
         path /a checkout/lib (offset 12)
Load command 1
          cmd LC_LOAD_DYLIB
         name /usr/lib/libSystem.B.dylib (offset 24)
Load command 2
          cmd LC_RPATH
         path @executable_path/../Frameworks (offset 12)
"""
        self.assertEqual(
            packager.rpaths(output), ["/a checkout/lib", "@executable_path/../Frameworks"]
        )

    def test_only_system_libraries_and_the_bundled_runtime_are_accepted(self):
        packager.audit_dependencies(
            ["/usr/lib/libSystem.B.dylib", "/System/Library/Frameworks/Metal.framework/Metal"],
            bundled=False,
        )
        packager.audit_dependencies(["@rpath/libomp.dylib"], bundled=True)
        for name in [
            "/opt/homebrew/lib/libomp.dylib",
            "@rpath/libOpenColorIO.dylib",
            "@rpath/libMissing.dylib",
            "/usr/library/libFake.dylib",
            "/usr/lib/../../opt/homebrew/lib/libFake.dylib",
            "@loader_path/../../outside.dylib",
        ]:
            with self.subTest(name=name), self.assertRaisesRegex(RuntimeError, "dependency"):
                packager.audit_dependencies([name], bundled=True)
        with self.assertRaises(RuntimeError):
            packager.audit_dependencies(["@rpath/libomp.dylib"], bundled=False)


class NoticeCollection(unittest.TestCase):
    def test_libraw_notices_follow_the_archive_pin_or_explicit_override(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)

            def check_notices(source):
                source.mkdir(parents=True)
                files = {
                    name: f"{source.name}: {name}".encode()
                    for name in ["COPYRIGHT", "LICENSE.LGPL", "LICENSE.CDDL"]
                }
                for name, data in files.items():
                    (source / name).write_bytes(data)
                output = root / "notices"
                packager.copy_libraw_notices(output)
                self.assertEqual(
                    {p.name: p.read_bytes() for p in (output / "LibRaw").iterdir()}, files
                )

            manifest = root / "crates/raw/native/libraw/source.txt"
            manifest.parent.mkdir(parents=True)
            with (
                patch.object(packager, "ROOT", root),
                patch.dict(packager.os.environ, {}, clear=True),
            ):
                for prefix in ["0123456789ab", "fedcba987654"]:
                    manifest.write_text(f"url=https://example/archive\nsha256={prefix}{'0' * 52}\n")
                    check_notices(
                        root / f".cache/native-deps/LibRaw-0.22.3-{prefix}-rawspeed-openmp"
                    )
                manifest.unlink()
                with patch.dict(packager.os.environ, {"LIBRAW_SOURCE": str(root / "shared")}):
                    check_notices(root / "shared")

    def test_rawspeed_notices_keep_the_embedded_database_and_dependency_pins(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            pins = root / "crates/raw/native/rawspeed/pins.txt"
            pins.parent.mkdir(parents=True)
            pins.write_text(f"revision={'a' * 40}\npugixml_version=1.15\n")
            prefix = root / f".cache/native-deps/rawspeed-{'a' * 12}-macos-arm64/share/licenses"
            prefix.mkdir(parents=True)
            names = ["RawSpeed-LGPL.txt", "RawSpeed-credits.txt", "cameras.xml", "pugixml.txt"]
            for name in names:
                (prefix / name).write_text(f"upstream {name}\n")
            output = root / "notices"
            with patch.object(packager, "ROOT", root):
                packager.copy_rawspeed_notices(output)
            self.assertEqual(
                {p.name for p in (output / "RawSpeed").iterdir()}, set(names + ["pins.txt"])
            )
            self.assertEqual((output / "RawSpeed/pins.txt").read_bytes(), pins.read_bytes())
            for name in names:
                self.assertEqual(
                    (output / "RawSpeed" / name).read_bytes(), (prefix / name).read_bytes()
                )
            (prefix / "cameras.xml").unlink()
            with patch.object(packager, "ROOT", root), self.assertRaises(FileNotFoundError):
                packager.copy_rawspeed_notices(output)

    def test_demosaic_notices_retain_both_shaders_bindings_credits_and_license(self):
        notices = packager.ROOT / "crates/raw/native/dht"
        kernels = packager.ROOT / "crates/core/src/photographic/camera/development"
        sources = [
            notices / "SOURCES.txt",
            notices / "README.md",
            notices / "LICENSE.LGPL-2.1",
            kernels / "dht.wgsl",
            kernels / "bayer.rs",
            kernels / "xtrans.rs",
            kernels / "xtrans.wgsl",
        ]
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            packager.copy_demosaic_notices(output)
            self.assertEqual(
                {p.name: p.read_bytes() for p in (output / "Demosaic").iterdir()},
                {p.name: p.read_bytes() for p in sources},
            )

    def test_missing_demosaic_source_fails_packaging(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = root / "crates/raw/native/dht/SOURCES.txt"
            manifest.parent.mkdir(parents=True)
            manifest.write_text("xtrans.wgsl\n")
            with (
                patch.object(packager, "ROOT", root),
                self.assertRaisesRegex(FileNotFoundError, "xtrans.wgsl"),
            ):
                packager.copy_demosaic_notices(root / "output")

    def test_colour_material_notices_include_the_academy_terms_without_runtime_blobs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            source = root / "assets/spektrafilm"
            source.mkdir(parents=True)
            files = {
                "LICENSE-code.txt": b"code terms\n",
                "LICENSE-data.txt": b"data terms\n",
                "NOTICE-Academy-APD.txt": "Academy notice: ©2010\n".encode(),
                "CHANGELOG.txt": b"modifications\n",
                "provenance.json": b'{"source": "historical reference"}\n',
            }
            for name, data in files.items():
                (source / name).write_bytes(data)
            (source / "catalog.json.z").write_bytes(b"compiled material data")
            formation = root / "assets/formation"
            formation.mkdir()
            (formation / "provenance.json").write_bytes(b'{"licence":"CC BY-SA 4.0"}')
            (formation / "stock.f32.z").write_bytes(b"layer exposure data")
            output = root / "notices"
            with patch.object(packager, "ROOT", root):
                packager.copy_spektrafilm_notices(output)
            copied = output / "formation"
            self.assertEqual(list(copied.iterdir()), [copied / "provenance.json"])
            self.assertEqual(
                (copied / "provenance.json").read_bytes(),
                (formation / "provenance.json").read_bytes(),
            )
            retained = output / "spektrafilm"
            self.assertEqual({path.name for path in retained.iterdir()}, set(files))
            for name, data in files.items():
                self.assertEqual((retained / name).read_bytes(), data)

    def test_material_notices_follow_bound_paper_and_negative_sources(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            files = {
                "assets/papers/README.md": b"material assumptions",
                "assets/papers/paper/source.json": b"paper source",
                "assets/negatives/negative/source.json": b"negative source",
                "assets/negatives/unbound/source.json": b"not in the compiled catalogue",
            }
            for name, data in files.items():
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            inputs = {
                name: hashlib.sha256(files[name]).hexdigest()
                for name in [
                    "assets/papers/paper/source.json",
                    "assets/negatives/negative/source.json",
                ]
            }
            inputs["native/helper.cpp"] = "producer hash, not a source notice"
            provenance = root / "assets/monochrome/provenance.json"
            provenance.parent.mkdir(parents=True)
            provenance.write_text(json.dumps({"inputs": inputs}))
            output = root / "notices"
            with patch.object(packager, "ROOT", root):
                packager.copy_monochrome_notices(output)
            self.assertEqual((output / "papers/paper/source.json").read_bytes(), b"paper source")
            self.assertEqual(
                (output / "negatives/negative/source.json").read_bytes(), b"negative source"
            )
            self.assertEqual(
                (output / "monochrome/provenance.json").read_bytes(), provenance.read_bytes()
            )
            self.assertEqual((output / "papers/README.md").read_bytes(), b"material assumptions")
            self.assertFalse((output / "negatives/unbound").exists())
            self.assertFalse((output / "native").exists())

    def test_nested_codec_and_font_notices_are_retained_without_binary_assets(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            crate = root / "crate"
            crate.mkdir()
            (crate / "Cargo.toml").touch()
            for name in [
                "LICENSE.MIT",
                "LICENSE.APACHE",
                "vendor/LICENSE",
                "fonts/OFL.txt",
                "fonts/UFL.txt",
                "fonts/Hack-Regular.txt",
            ]:
                path = crate / name
                path.parent.mkdir(exist_ok=True)
                path.write_text(f"copyright and permission for {name}")
            (crate / "fonts/font.ttf").write_bytes(b"font data")
            (crate / "copying.rs").write_text("// Not a license document")
            package = {
                "name": "fixture",
                "version": "1",
                "manifest_path": str(crate / "Cargo.toml"),
            }
            output = root / "output"
            files = collect_rust_notices(package, output, [])
            self.assertEqual(
                set(files),
                {
                    "LICENSE.MIT",
                    "LICENSE.APACHE",
                    "vendor/LICENSE",
                    "fonts/OFL.txt",
                    "fonts/UFL.txt",
                    "fonts/Hack-Regular.txt",
                },
            )
            for name in files:
                self.assertEqual((output / name).read_bytes(), (crate / name).read_bytes())
            self.assertFalse((output / "fonts/font.ttf").exists())

    def test_missing_notices_stay_unresolved_and_supplements_are_version_specific(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = root / "Cargo.toml"
            manifest.touch()
            package = {"name": "fixture", "version": "2", "manifest_path": str(manifest)}
            supplement = [
                {
                    "packages": ["fixture@1"],
                    "copyright": "Copyright fixture author",
                    "source": "reviewed upstream",
                }
            ]
            licenses = root / "licenses"
            licenses.mkdir()
            shutil.copy2(packager.ROOT / "licenses/MIT-permission.txt", licenses)
            self.assertEqual(
                collect_rust_notices(package, root / "out", supplement, licenses),
                [],
            )
            package["version"] = "1"
            files = collect_rust_notices(package, root / "out", supplement, licenses)
            self.assertIn("LICENSE-MIT-supplemental.txt", files)
            notice = (root / "out/LICENSE-MIT-supplemental.txt").read_text()
            self.assertIn("Copyright fixture author", notice)
            self.assertIn("Permission is hereby granted", notice)
            self.assertIn("THE SOFTWARE IS PROVIDED", notice)
            # No MIT template exists in the injected licenses directory yet;
            # the template is a real repository license file.
            self.assertTrue((packager.ROOT / "licenses/MIT-permission.txt").is_file())

    def test_text_mode_supplements_pin_upstream_notice_bytes_with_provenance(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            manifest = root / "Cargo.toml"
            manifest.touch()
            package = {"name": "fixture", "version": "1", "manifest_path": str(manifest)}
            supplement = [
                {
                    "packages": ["fixture@1"],
                    "mode": "text",
                    "file": "fixture-LICENSE.md",
                    "source": "https://example/fixture/blob/deadbeef/LICENSE.md",
                    "note": "pinned VCS commit rewritten away upstream",
                }
            ]
            notice = root / "licenses" / "fixture-LICENSE.md"
            notice.parent.mkdir()
            notice.write_text("upstream pointer notice bytes\n")
            files = collect_rust_notices(package, root / "out", supplement, root / "licenses")
            self.assertIn("fixture-LICENSE.md", files)
            self.assertEqual((root / "out/fixture-LICENSE.md").read_bytes(), notice.read_bytes())
            self.assertFalse((root / "out/LICENSE-MIT-supplemental.txt").exists())
            provenance = json.loads((root / "out/notice-provenance.json").read_text())
            self.assertEqual(provenance["packages"], ["fixture@1"])
            self.assertEqual(provenance["mode"], "text")
            self.assertEqual(
                provenance["source"], "https://example/fixture/blob/deadbeef/LICENSE.md"
            )
            self.assertIn("rewritten away", provenance["note"])


class ModelResources(unittest.TestCase):
    def test_each_consumer_pins_its_own_inference_inputs(self):
        owned_inputs = {
            "crates/dinov2/model": {"backbone.onnx", "position-210.f32", "position-336.f32"},
            "crates/dust-detection/model": {"local.onnx", "verify.onnx"},
            "crates/core/model/photo": {"clockwise-turn.f64", "expected-colour.onnx"},
        }
        for directory, expected_names in owned_inputs.items():
            with self.subTest(directory=directory):
                owner = packager.ROOT / directory
                manifest = (owner / "inference.sha256").read_text().splitlines()
                recorded = set()
                for line in manifest:
                    expected, name = line.split("  ", 1)
                    self.assertIn(name, expected_names)
                    self.assertNotIn(name, recorded)
                    recorded.add(name)
                    digest = hashlib.sha256((owner / name).read_bytes()).hexdigest()
                    self.assertEqual(digest, expected, name)
                self.assertEqual(recorded, expected_names)

    def test_dust_export_sources_exclude_training_traces(self):
        sources = packager.ROOT / "crates/dust-detection/model/export"
        for name in ("local.pt", "verify.pt"):
            with self.subTest(model=name), zipfile.ZipFile(sources / name) as model:
                for member in model.namelist():
                    self.assertFalse(member.endswith((".debug_pkl", "/traced_inputs.pkl")), member)
                    self.assertNotIn("/traced_inputs/", member)


class VendoredSource(unittest.TestCase):
    def test_dng_notices_keep_separate_sdk_and_dependency_terms_verbatim(self):
        with tempfile.TemporaryDirectory() as temporary:
            output = Path(temporary)
            copy_dng_notices(packager.ROOT, output)
            for name in (
                "LICENSE.txt",
                "libjpeg/README",
                "libjxl/libjxl/LICENSE",
                "libjxl/libjxl/third_party/highway/LICENSE",
                "libjxl/libjxl/third_party/brotli/LICENSE",
                "xmp/toolkit/XMPCore/third-party/uuid/source/COPYING",
            ):
                self.assertEqual(
                    (output / name).read_bytes(),
                    (packager.ROOT / "vendor/dng-sdk" / name).read_bytes(),
                )
            self.assertEqual(
                (output / "BSL-1.0.txt").read_bytes(),
                (packager.ROOT / "licenses/BSL-1.0.txt").read_bytes(),
            )

    def test_missing_dng_dependency_notice_fails_packaging(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            for name in SDK_NOTICES:
                if name != "libjxl/libjxl/LICENSE":
                    path = root / "vendor/dng-sdk" / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_text(f"fixture: {name}\n")
            with self.assertRaisesRegex(FileNotFoundError, "libjxl/libjxl/LICENSE"):
                copy_dng_notices(root, root / "output")

    def test_upstream_bytes_and_complete_manifest_are_preserved(self):
        root = Path(__file__).resolve().parents[1] / "vendor/dng-sdk"
        recorded = set()
        for line in (root / "SHA256SUMS").read_text().splitlines():
            digest, name = line.split("  ", 1)
            self.assertNotIn(name, recorded)
            recorded.add(name)
            self.assertEqual(hashlib.sha256((root / name).read_bytes()).hexdigest(), digest, name)
        actual = {str(p.relative_to(root)) for p in root.rglob("*") if p.is_file()}
        self.assertEqual(actual - {"SHA256SUMS", "PROVENANCE.md"}, recorded)


@unittest.skipUnless(sys.platform == "darwin", "Requires Apple's loader and signing tools")
class RelocatedBundle(unittest.TestCase):
    def test_verifier_runs_a_signed_bundle_and_rejects_checkout_rpaths(self):
        cache = Path(__file__).resolve().parents[1] / ".cache"
        cache.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="package test ", dir=cache) as directory:
            root = Path(directory)
            bundle = root / "Antitone.app"
            binary = bundle / "Contents/MacOS/antitone"
            runtime = bundle / "Contents/Frameworks/libomp.dylib"
            notices = bundle / "Contents/Resources/Licenses"
            notice = notices / "DINOv2/DINOv2-LICENSE"
            binary.parent.mkdir(parents=True)
            runtime.parent.mkdir(parents=True)
            notice.parent.mkdir(parents=True)
            notice.write_text("upstream notice fixture")
            packager.copy_demosaic_notices(notices)
            packager.package_plugin(packager.ROOT, bundle / "Contents/Resources", "1.2.3")
            (root / "runtime.c").write_text("int fixture_value(void) { return 7; }\n")
            (root / "main.c").write_text(
                """#include <dlfcn.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int fixture_value(void);

int main(int argc, char **argv) {
    if (argc != 2 || fixture_value() != 7) return 1;
    if (strcmp(argv[1], "--check-photo-analysis-runtime") == 0 || strcmp(argv[1], "--check-dust-runtime") == 0) {
        puts("Burn Flex");
    } else if (strcmp(argv[1], "--lightroom-protocol-version") == 0) {
        puts("5");
    } else {
        puts("Antitone 1.2.3");
    }
    return 0;
}
"""
            )

            def run(*args):
                subprocess.run(list(map(str, args)), check=True)

            run(
                "clang",
                "-dynamiclib",
                root / "runtime.c",
                "-o",
                runtime,
                "-Wl,-install_name,@rpath/libomp.dylib",
                "-Wl,-headerpad_max_install_names",
            )
            run(
                "clang",
                root / "main.c",
                runtime,
                "-o",
                binary,
                "-Wl,-rpath,@executable_path/../Frameworks",
                "-Wl,-headerpad_max_install_names",
            )
            with (bundle / "Contents/Info.plist").open("wb") as file:
                plistlib.dump(
                    {
                        "CFBundleExecutable": "antitone",
                        "CFBundleIdentifier": "local.antitone.fixture",
                        "CFBundlePackageType": "APPL",
                    },
                    file,
                )
            for path in (runtime, bundle):
                run("codesign", "--force", "--sign", "-", path)
            packager.verify_bundle(bundle, "1.2.3")

            shaders = notices / "Demosaic"
            xtrans = shaders / "xtrans.wgsl"
            original = xtrans.read_bytes()
            xtrans.write_bytes((shaders / "dht.wgsl").read_bytes())
            run("codesign", "--force", "--sign", "-", bundle)
            with self.assertRaisesRegex(RuntimeError, "demosaicing material: xtrans.wgsl"):
                packager.verify_bundle(bundle, "1.2.3")
            xtrans.write_bytes(original)

            # A valid signature alone cannot establish that the plug-in matches the executable.
            plugin = bundle / "Contents/Resources/Antitone.lrplugin"
            manifest = plugin / "package.json"
            original = manifest.read_bytes()
            manifest.write_text(json.dumps({**json.loads(original), "protocol": 4}))
            run("codesign", "--force", "--sign", "-", bundle)
            with self.assertRaisesRegex(ValueError, "versions do not match"):
                packager.verify_bundle(bundle, "1.2.3")
            manifest.write_bytes(original)

            notice.rename(root / notice.name)
            with self.assertRaisesRegex(RuntimeError, "DINOv2 license is missing"):
                packager.verify_bundle(bundle, "1.2.3")
            (root / notice.name).rename(notice)
            run("install_name_tool", "-add_rpath", str(root / "checkout"), runtime)
            with self.assertRaisesRegex(RuntimeError, "search paths.*libomp"):
                packager.verify_bundle(bundle, "1.2.3")
            run("install_name_tool", "-delete_rpath", str(root / "checkout"), runtime)
            run("install_name_tool", "-add_rpath", str(root / "checkout"), binary)
            with self.assertRaisesRegex(RuntimeError, "search paths.*MacOS/antitone"):
                packager.verify_bundle(bundle, "1.2.3")
            runtime.unlink()
            with self.assertRaisesRegex(RuntimeError, "missing: libomp"):
                packager.verify_bundle(bundle, "1.2.3")
