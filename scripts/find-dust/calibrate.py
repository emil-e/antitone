"""Suggest a pooled operating cutoff and report its review burden on validation frames."""

import argparse
import json
from pathlib import Path

import numpy as np

from train import frames, measurements


def cutoff(scores, per_frame):
    ordered = sorted((s for frame in scores for s in frame), reverse=True)
    budget = len(scores) * per_frame
    if not 0 < budget <= len(ordered):
        raise ValueError("Validation cohort cannot supply the requested budget")
    threshold = ordered[budget - 1]
    return dict(cutoff=threshold, counts=[sum(s >= threshold for s in frame) for frame in scores])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("frames", type=Path)
    parser.add_argument("model", type=Path)
    parser.add_argument("--per-frame", type=int, default=8)
    args = parser.parse_args()
    model = json.loads(args.model.read_text())
    scores = []
    for _, path in frames(args.frames, "validation"):
        points, features = measurements(path)
        b = np.asarray(model["b"])
        values = np.clip((features - model["mu"]) / model["sd"], -5, 5) @ b[:-1] + b[-1]
        kept = []
        available = np.ones(len(values), dtype=bool)
        for i in np.argsort(-values, kind="stable"):
            if available[i]:
                kept.append(values[i])
                available &= np.sum((points - points[i]) ** 2, axis=1) > 32**2
        scores.append(kept)
    print(json.dumps(cutoff(scores, args.per_frame)))
