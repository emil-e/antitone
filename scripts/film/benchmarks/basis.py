"""Compare film matrices on the same charts, including leave-one-stock-out refits."""

import argparse
from contextlib import redirect_stdout
import csv
from pathlib import Path
import sys
from zipfile import BadZipFile

import numpy as np

from .. import charts
from ..chart_inputs import seed, simulation_fits
from ..inputs import archive


def solutions(observations):
    """Exclude the entire stock, including its normalization terms, from each refit."""
    initial = seed()
    cases = [(stock, fn) for (stock, _), fn in observations.items()]
    joint = charts.refine(initial, cases)
    for held in sorted({stock for stock, _ in cases}):
        rest = [(stock, fn) for stock, fn in cases if stock != held]
        if not rest:
            raise ValueError("stock exclusion requires at least two stocks")
        yield (
            held,
            {
                **simulation_fits(),
                "seed": initial,
                "refined": joint,
                "excluded": charts.refine(initial, rest),
            },
        )


def rms(errors):
    """RMS length in the a,b plane and RMS stops; omit absent frame pairs."""
    if not len(errors):
        return ["", ""]
    ab = np.sqrt(np.mean(np.sum(errors[:, :2] ** 2, axis=1)))
    stops = np.sqrt(np.mean(errors[:, 2] ** 2))
    return [f"{ab:.5f}", f"{stops:.5f}"]


def report(path):
    observations = {}
    # The authoring reader prints source digests. Keep stdout machine-readable.
    with archive(path) as bank, redirect_stdout(sys.stderr):
        if not np.array_equal(bank["seed"], seed()):
            raise ValueError("expected restrained S4 charts")
        for key in bank.files:
            if key.endswith("/density"):
                stock, name, _ = key.split("/")
                observations[stock, name] = charts.series(
                    bank, f"{stock}/{name}/", bank["ap1_to_bradford"], bank["ap1_to_xyz_d65"]
                )
    if not observations:
        raise ValueError("expected measured chart densities")
    yield ["series", "model", "samples", "ab", "stops", "pairs", "drift_ab", "drift_stops"]
    for held, models in solutions(observations):
        for (stock, name), evaluate in observations.items():
            if stock == held:
                for model, pair in models.items():
                    errors, drift, _ = evaluate(pair)
                    yield [name, model, len(errors), *rms(errors), len(drift), *rms(drift)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("charts", type=Path)
    args = parser.parse_args()
    try:
        with np.errstate(divide="raise", invalid="raise", over="raise"):
            rows = list(report(args.charts))
    except (
        OSError,
        EOFError,
        BadZipFile,
        ValueError,
        FloatingPointError,
        KeyError,
        np.linalg.LinAlgError,
    ) as error:
        parser.error(str(error))
    csv.writer(sys.stdout, lineterminator="\n").writerows(rows)


if __name__ == "__main__":
    main()
