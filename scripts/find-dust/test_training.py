import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import numpy as np

from calibrate import cutoff
from train import frames, supervision


class TrainingTests(unittest.TestCase):
    def test_manual_strokes_and_reviews_leave_unmarked_and_conflicting_sites_unlabelled(self):
        points = np.array([[10, 4], [40, 4], [80, 4], [120, 4], [180, 4]])
        marks = [[[0, 0], [20, 0]], [[120, 5]]]
        reviews = [([40, 4], "N"), ([80, 4], "Y"), ([120, 4], "N")]
        np.testing.assert_array_equal(supervision(points, marks, reviews), [1, 0, 1, -1, -1])

    def test_held_out_roll_must_not_appear_in_training(self):
        with TemporaryDirectory() as directory:
            path = Path(directory) / "manifest.json"
            rows = [
                dict(roll="a", split="train", table="first"),
                dict(roll="b", split="reserve", table="second"),
            ]
            path.write_text(json.dumps(rows))
            self.assertEqual(frames(path, "train"), [(rows[0], (path.parent / "first").resolve())])
            rows[1]["roll"] = "a"
            path.write_text(json.dumps(rows))
            with self.assertRaisesRegex(ValueError, "crosses splits"):
                frames(path, "train")

    def test_pooled_calibration_preserves_empty_scans_and_reports_ties(self):
        self.assertEqual(cutoff([[], [4, 3, 3, 2]], 1), dict(cutoff=3, counts=[0, 3]))


if __name__ == "__main__":
    unittest.main()
