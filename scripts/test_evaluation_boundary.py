"""Check the evaluator's package boundary without a GPU or native libraries."""

import json
from pathlib import Path
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1]


class EvaluationBoundary(unittest.TestCase):
    def test_only_the_gpu_runtime_is_shared_with_evaluation(self):
        metadata = subprocess.check_output(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
            cwd=ROOT,
            text=True,
        )
        packages = {package["name"]: package for package in json.loads(metadata)["packages"]}
        allowed = {"antitone-evaluation": {"antitone-gpu"}, "antitone-gpu": set()}
        for name, siblings in allowed.items():
            for dependency in packages[name]["dependencies"]:
                if name == "antitone-gpu" and dependency["kind"] == "dev":
                    continue
                # Cargo metadata includes renamed, optional and platform-specific declarations,
                # including test and build dependencies without resolving or compiling them.
                path = dependency.get("path")
                target = dependency["name"]
                if path is None and not target.startswith("antitone"):
                    continue
                edge = f"{name} → {target} ({dependency['kind'] or 'normal'})"
                with self.subTest(edge=edge):
                    self.assertIn(target, siblings)
                    manifest = Path(packages[target]["manifest_path"])
                    self.assertIsNotNone(path, "use the workspace package")
                    self.assertEqual(Path(path).resolve(), manifest.parent.resolve())
