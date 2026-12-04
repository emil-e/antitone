"""Fit the native dust scorer from private labelled candidate measurements."""

import argparse
import json
from pathlib import Path

import numpy as np
from scipy.optimize import minimize
from scipy.special import expit


def frames(manifest, split):
    groups, files, selected = {}, set(), []
    for row in json.loads(manifest.read_text()):
        roll, part = row["roll"], row["split"]
        path = (manifest.parent / row["table"]).resolve()
        if not roll or part not in ("train", "validation", "test", "reserve"):
            raise ValueError(f"Invalid roll/split: {row}")
        if groups.setdefault(roll, part) != part or path in files:
            raise ValueError(f"Roll crosses splits or table repeated: {row}")
        files.add(path)
        if part == split:
            selected.append((row, path))
    return selected


def measurements(path):
    rows = json.loads(path.read_text())
    points = np.asarray([r["point"] for r in rows], dtype=int).reshape(-1, 2)
    x = np.asarray([r["features"] for r in rows], dtype=float).reshape(len(rows), 42)
    if not np.isfinite(x).all():
        raise ValueError(f"Nonfinite measurements: {path}")
    return points, x


def supervision(points, marks, reviews):
    """Assign at most one candidate per manual target; unreviewed background is unknown."""
    positive = set()
    for stroke in marks:
        m = np.asarray(stroke, dtype=float)
        if m.shape != (len(m), 2) or not len(m) or not np.isfinite(m).all():
            raise ValueError("Invalid target geometry")
        if not len(points):
            continue
        distance = np.full(len(points), np.inf)
        for a, b in zip(m, m[1:] if len(m) > 1 else m):
            ab = b - a
            off = points - a
            t = np.clip(off @ ab / max(1e-10, ab @ ab), 0, 1)
            distance = np.minimum(distance, np.linalg.norm(off - t[:, None] * ab, axis=1))
        i = int(np.argmin(distance))
        if distance[i] <= 16:
            positive.add(i)
    labels = {}
    positions = set(map(tuple, points))
    for point, grade in reviews:
        point = tuple(point)
        if grade not in ("Y", "N", "U") or point not in positions or point in labels:
            raise ValueError("Invalid or duplicated candidate review")
        labels[point] = grade
    y = np.full(len(points), -1)
    for i, point in enumerate(points):
        grade = labels.get(tuple(point))
        if i in positive:
            if grade != "N":
                y[i] = 1
        elif grade in ("Y", "N"):
            y[i] = int(grade == "Y")
    return y


def fit(manifest):
    x, y, rolls = [], [], []
    for frame, path in frames(manifest, "train"):
        points, features = measurements(path)
        labels = supervision(points, frame.get("marks", []), frame.get("reviews", []))
        keep = labels >= 0
        x.extend(features[keep])
        y.extend(labels[keep])
        rolls.extend([frame["roll"]] * sum(keep))
    x, y, rolls = np.asarray(x), np.asarray(y), np.asarray(rolls)
    if set(y) != {0, 1}:
        raise ValueError("Both supervised classes are needed")
    mu, sd = x.mean(axis=0), x.std(axis=0).clip(1e-4)
    z = np.clip((x - mu) / sd, -5, 5)
    weights = np.zeros(len(y))
    for label in (0, 1):
        keep = y == label
        groups, inverse, counts = np.unique(rolls[keep], return_inverse=True, return_counts=True)
        weights[keep] = 0.5 / (len(groups) * counts[inverse])

    def objective(b):
        score = z @ b[:-1] + b[-1]
        loss = weights @ (np.logaddexp(0, score) - y * score) + 0.015 * (b[:-1] @ b[:-1])
        delta = weights * (expit(score) - y)
        return loss, np.r_[delta @ z + 0.03 * b[:-1], delta.sum()]

    opt = minimize(
        objective,
        np.zeros(43),
        jac=True,
        method="L-BFGS-B",
        options={"maxiter": 500, "ftol": 1e-12},
    )
    if not opt.success:
        raise ValueError(opt.message)
    return {"mu": mu.tolist(), "sd": sd.tolist(), "b": opt.x.tolist()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.write_text(json.dumps(fit(args.manifest), allow_nan=False))
