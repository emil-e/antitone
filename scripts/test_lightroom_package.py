"""The distributed plug-in is versioned, complete and free of local configuration."""

import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import unittest

SPEC = importlib.util.spec_from_file_location(
    "lightroom_package", Path(__file__).with_name("lightroom_package.py")
)
package = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(package)
ROOT = Path(__file__).resolve().parents[1]


class PluginPackage(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(dir=ROOT / ".cache")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.source = self.root / "source"
        bundle = self.source / "integrations/lightroom/Antitone.lrplugin"
        shutil.copytree(ROOT / "integrations/lightroom/Antitone.lrplugin", bundle)
        shutil.copyfile(ROOT / "LICENSE", self.source / "LICENSE")
        (bundle / "Config.local.lua").write_text('return { executable = "/private/build" }')
        (bundle / "scratch.txt").write_text("not a release input")
        for name in ("Sessions.lua", "Finish.lua", "Reveal.lua"):
            (bundle / name).write_text("obsolete source must not ship")

    def test_payload_is_allowlisted_and_versioned_without_modifying_source(self):
        path = package.package_plugin(self.source, self.root, "1.2.3")
        package.verify_plugin(self.root, "1.2.3", 5)
        self.assertEqual(path.name, "Antitone.lrplugin")
        names = {file.name for file in path.iterdir()}
        self.assertIn("OpenSavedProject.lua", names)
        self.assertIn("Launch.ps1", names)
        self.assertNotIn("Config.local.lua", names)
        self.assertNotIn("scratch.txt", names)
        for obsolete in ("Sessions.lua", "Finish.lua", "Reveal.lua"):
            self.assertNotIn(obsolete, names)
        info = (path / "Info.lua").read_text()
        self.assertIn("VERSION = { major = 1, minor = 2, revision = 3 }", info)
        self.assertIn("com.antitone.lightroom.experiment", info)
        self.assertIn("Copyright (c) 2019 rxi", (path / "json.lua").read_text())
        manifest = json.loads((path / "package.json").read_bytes())
        self.assertEqual(manifest["protocol"], 5)
        original = (self.source / "integrations/lightroom/Antitone.lrplugin/Info.lua").read_text()
        self.assertIn("major = 0, minor = 1", original)

    def test_manifest_cannot_override_the_protocol_in_the_plugin(self):
        path = package.package_plugin(self.source, self.root, "1.2.3")
        manifest = path / "package.json"
        data = json.loads(manifest.read_bytes())
        data["protocol"] = 4
        manifest.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "protocol does not match"):
            package.verify_plugin(self.root, "1.2.3", 4)

    def test_relocated_bundle_rejects_a_mismatched_application_or_changed_payload(self):
        path = package.package_plugin(self.source, self.root, "1.2.3")
        relocated = self.root / "portable application"
        bundle = shutil.copytree(path, relocated / path.name)
        package.verify_plugin(relocated, "1.2.3", 5)
        for version, protocol in [("1.2.4", 5), ("1.2.3", 4)]:
            with self.assertRaisesRegex(ValueError, "versions do not match"):
                package.verify_plugin(relocated, version, protocol)
        extra = bundle / "Config.local.lua"
        extra.touch()
        with self.assertRaisesRegex(ValueError, "Unexpected or missing"):
            package.verify_plugin(relocated, "1.2.3", 5)
        extra.unlink()
        (bundle / "Config.lua").write_text("-- changed")
        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            package.verify_plugin(relocated, "1.2.3", 5)


if __name__ == "__main__":
    unittest.main()
