"""Release assembly rejects incomplete or mismatched inputs before publication."""

import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile


SPEC = importlib.util.spec_from_file_location(
    "prepare_release", Path(__file__).with_name("prepare-release.py")
)
release = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.macos = self.root / "macos"
        self.windows = self.root / "windows"
        self.output = self.root / "release"
        self.source_url = "https://github.com/example/antitone/tree/abcd1234"
        self.write_source_file(
            "Cargo.lock",
            """[[package]]
name = "antitone"
version = "1.2.3"

[[package]]
name = "build-helper"
version = "2.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "build-helper"
version = "3.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
""",
        )
        self.write_source_file(
            "crates/raw/native/libraw/source.txt", "url=https://example.com/libraw\n"
        )
        self.write_source_file(
            "crates/raw/native/rawspeed/pins.txt",
            "url=https://example.com/rawspeed\npugixml_url=https://example.com/pugixml\n",
        )
        self.write_source_file("native/openmp/pins.txt", "url=https://example.com/openmp\n")
        self.inputs = [
            (self.macos, release.PACKAGES[0]),
            (self.windows, release.PACKAGES[1]),
        ]
        for directory, name in self.inputs:
            directory.mkdir(exist_ok=True)
            with zipfile.ZipFile(directory / name, "w") as archive:
                archive.writestr("package/application", name.encode())
            self.checksum(directory, name)

    def write_source_file(self, name, text):
        target = self.root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")

    @staticmethod
    def checksum(directory, name):
        digest = hashlib.sha256((directory / name).read_bytes()).hexdigest()
        manifest = directory / "SHA256SUMS"
        manifest.write_text(f"{digest}  {name}\n", encoding="ascii")

    def assemble(self):
        with patch.object(release, "ROOT", self.root):
            release.assemble(
                self.macos, self.windows, self.output, tag="v1.2.3", source_url=self.source_url
            )

    def test_release_archives_are_versioned_and_match_the_combined_manifest(self):
        self.assemble()
        expected_names = [
            "Antitone-macos-arm64-v1.2.3.zip",
            "Antitone-windows-x64-v1.2.3.zip",
        ]
        self.assertCountEqual(
            (path.name for path in self.output.iterdir()),
            [*expected_names, "SHA256SUMS", "SOURCES.md"],
        )
        expected_checksums = []
        for (directory, name), asset_name in zip(self.inputs, expected_names, strict=True):
            source = (directory / name).read_bytes()
            self.assertEqual((self.output / asset_name).read_bytes(), source)
            expected_checksums.append(f"{hashlib.sha256(source).hexdigest()}  {asset_name}")
        self.assertCountEqual(
            (self.output / "SHA256SUMS").read_text().splitlines(),
            expected_checksums,
        )

    def test_source_links_include_the_release_commit_native_pins_and_each_locked_version(self):
        self.assemble()
        index = (self.output / "SOURCES.md").read_text(encoding="utf-8")
        for link in (
            self.source_url,
            f"{self.source_url}/docs/build-and-run.md#rebuild-with-modified-raw-libraries",
            "https://example.com/libraw",
            "https://example.com/rawspeed",
            "https://example.com/pugixml",
            "https://example.com/openmp",
            "https://static.crates.io/crates/build-helper/build-helper-2.1.0.crate",
            "https://static.crates.io/crates/build-helper/build-helper-3.0.0.crate",
        ):
            self.assertIn(f"]({link})", index)
        self.assertNotIn("antitone-1.2.3.crate", index)

    def test_unmapped_rust_dependency_prevents_release_assembly(self):
        self.write_source_file(
            "Cargo.lock",
            '[[package]]\nname = "custom"\nversion = "1.0.0"\nsource = "git+https://example.com/custom"\n',
        )
        with self.assertRaisesRegex(ValueError, "No source download rule for custom"):
            self.assemble()
        self.assertFalse(self.output.exists())

    def test_missing_platform_archive_never_creates_publishable_output(self):
        for directory, name in self.inputs:
            with self.subTest(platform=name):
                archive = directory / name
                original = archive.read_bytes()
                archive.unlink()
                with self.assertRaises(FileNotFoundError):
                    self.assemble()
                self.assertFalse(self.output.exists())
                archive.write_bytes(original)

    def test_changed_archive_is_rejected_even_when_it_is_still_a_valid_zip(self):
        for directory, name in self.inputs:
            with self.subTest(platform=name):
                original = (directory / name).read_bytes()
                with zipfile.ZipFile(directory / name, "a") as archive:
                    archive.writestr("unexpected", b"changed")
                with self.assertRaisesRegex(ValueError, "SHA-256 mismatch"):
                    self.assemble()
                self.assertFalse(self.output.exists())
                (directory / name).write_bytes(original)

    def test_wrong_package_and_extra_checksum_entries_are_rejected(self):
        manifest = self.windows / "SHA256SUMS"
        original = manifest.read_text()
        for text in [original.replace(release.PACKAGES[1], "other.zip"), original * 2]:
            with self.subTest(manifest=text):
                manifest.write_text(text)
                with self.assertRaisesRegex(ValueError, "exactly one checksum"):
                    self.assemble()
                self.assertFalse(self.output.exists())

    def test_valid_digest_does_not_make_an_empty_or_invalid_zip_a_package(self):
        name = release.PACKAGES[1]
        for invalid_zip in [False, True]:
            with self.subTest(invalid_zip=invalid_zip):
                if invalid_zip:
                    (self.windows / name).write_bytes(b"not a zip")
                else:
                    with zipfile.ZipFile(self.windows / name, "w"):
                        pass
                self.checksum(self.windows, name)
                with self.assertRaises((ValueError, zipfile.BadZipFile)):
                    self.assemble()
                self.assertFalse(self.output.exists())

    def test_existing_output_is_never_overwritten(self):
        self.output.mkdir()
        sentinel = self.output / "existing"
        sentinel.write_bytes(b"keep")
        with self.assertRaises(FileExistsError):
            self.assemble()
        self.assertEqual(sentinel.read_bytes(), b"keep")

    def test_tag_matches_the_package_not_another_workspace_member(self):
        manifest = self.root / "Cargo.toml"
        manifest.write_text('[package]\nversion = "1.2.3"\n[workspace]\nmembers = ["tool"]\n')
        release.validate_tag("v1.2.3", manifest)
        for tag in ["1.2.3", "v1.2.4", "v", "v1.2.3-extra"]:
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.validate_tag(tag, manifest)


if __name__ == "__main__":
    unittest.main()
