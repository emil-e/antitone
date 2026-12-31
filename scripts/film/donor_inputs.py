"""Read Kodak spectral plots into private observations, or prepare optics.npz from them."""

import argparse
from hashlib import sha256
from pathlib import Path

import numpy as np

from .fit import WAVELENGTH
from .materials import LIBRARY, ROOT, read, write_material
from .negative_response import neutral_spectra
from .optics import STILLS, VISION3

SOURCES = ROOT / "studies/scanner-characterization/optics-sources.json"
MEASUREMENTS = LIBRARY / "measurements"
NEUTRAL = ["nm", "minimum", "midscale"]
DYES = ["nm", "cyan", "magenta", "yellow"]


def trace(drawings, path, frame, nm, still):
    """Interpolate a plotted centreline, retaining the sampling of each sheet series."""
    # Some 5219 drawings span multiple dyes. Each slice selects items from one drawing.
    slices = [(path, 0, None)] if isinstance(path, int) else path
    points = []
    t = np.linspace(0, 1, 80 if still else 101)[:, None, None]
    for index, start, stop in slices:
        for kind, *controls in drawings[index]["items"][start:stop]:
            if kind not in ("l", "c"):
                raise ValueError(f"unexpected drawing item {kind}")
            if kind == "l" and not still:
                points.extend(controls)
                continue
            curve = np.array(controls)[None]
            while curve.shape[1] > 1:
                curve = (1 - t) * curve[:, :-1] + t * curve[:, 1:]
            points.extend(curve[:, 0])

    left, top, right, bottom = frame
    x, y = np.array(points).T
    order = np.argsort(x)
    width = 300 if still else 400
    wavelength = 400 + (x[order] - left) * width / (right - left)
    density = (bottom - y[order]) * (2.5 if still else 2) / (bottom - top)
    if still:
        wavelength[[0, -1]] = np.rint(wavelength[[0, -1]])
    else:
        density -= 0.2
    samples = np.interp(nm, wavelength, density, left=np.nan, right=np.nan)
    return samples if still else samples.round(6)


def attribution(source):
    # 5203's published measurement and additional tail come from the same PDF.
    sheet = read(MEASUREMENTS / source["library"]) if "library" in source else source
    return {key: sheet[key] for key in ("publication", "url", "pdf_sha256")}


def wavelengths(source):
    first, last = source["range_nm"]
    return np.arange(first, last + 1, 5)


def extract(directory, name, source):
    citation = attribution(source)
    path = directory / Path(citation["url"]).name
    data = path.read_bytes()
    if sha256(data).hexdigest() != citation["pdf_sha256"]:
        raise ValueError(f"{path}: wrong PDF for {citation['publication']}")

    import pymupdf

    with pymupdf.open(stream=data, filetype="pdf") as document:
        drawings = document[source["page"] - 1].get_drawings()
    frame = drawings[source["frame"]]["rect"]
    still = name in STILLS
    nm = wavelengths(source)
    curves = [trace(drawings, p, frame, nm, still) for p in source["paths"]]
    if still:
        method = "Absolute diffuse densities, including minimum, from PDF vector centrelines."
    else:
        method = (
            "Peak-normalized CMY densities above minimum from PDF vector centrelines, "
            "rounded to six decimals."
        )
    if name == "5219":
        method += " Assigned cyan and yellow by absorption peak, opposite the printed labels."
    return {
        **citation,
        "page": source["page"],
        "figure": "Spectral Dye Density Curves",
        "method": method,
        "columns": NEUTRAL if still else DYES,
        "samples": [[int(w), *values] for w, *values in zip(nm, *curves, strict=True)],
    }


def observations(name, source, record):
    """Return wavelength and the original ordinates, before subtraction or extension."""
    parts = []
    if "library" in source:
        chart = read(MEASUREMENTS / source["library"])
        if name in STILLS:
            parts.append(np.column_stack((np.arange(400, 701, 5), *neutral_spectra(chart))))
        else:
            parts.append(np.column_stack((np.arange(405, 701, 5), chart["dyes"])))
    if "record" in source:
        expected = attribution(source) | {"page": source["page"]}
        if any(record[key] != value for key, value in expected.items()):
            raise ValueError(f"{name}: expected {expected['publication']}")
        columns = NEUTRAL if name in STILLS else DYES
        nm = wavelengths(source)
        samples = np.asarray(record["samples"])
        if (
            record["columns"] != columns
            or samples.shape != (len(nm), len(columns))
            or samples.dtype.kind not in "iuf"
            or not np.array_equal(samples[:, 0], nm)
        ):
            raise ValueError(f"{name}: expected {columns} on {nm[0]}:5:{nm[-1]} nm")
        parts.append(samples)
    rows = np.vstack(parts).astype("<f8")
    if not np.isfinite(rows).all():
        raise ValueError(f"{name}: non-finite observations")
    return rows


def pack(name, rows):
    nm, *curves = rows.T
    if name in STILLS:
        base, mid = curves
        if np.any(base < 0) or np.any(mid <= base):
            raise ValueError(f"{name}: expected nonnegative minimum and positive net midscale")
        curves = [base, mid - base]
    bands = [np.interp(WAVELENGTH, nm, curve) for curve in curves]
    if name in STILLS:
        bands.append(np.isin(WAVELENGTH, nm))
    return np.column_stack(bands)


def prepare(args):
    sources = read(SOURCES)
    records = {}
    for name, source in sources.items():
        if "record" in source:
            records[name] = (
                extract(args.sheets, name, source)
                if args.sheets
                else read(args.measurements / source["record"])
            )

    tables = {}
    for name in (*STILLS, *VISION3):
        source = sources[name]
        rows = observations(name, source, records.get(name))
        digest = sha256(rows.tobytes()).hexdigest()
        matches = digest == source["samples_sha256"]
        print(name, digest, "reference" if matches else "changed")
        if args.sheets and not matches:
            raise ValueError(f"{name}: unexpected sheet readings; check PDF reader and library")
        if args.measurements:
            tables[name] = pack(name, rows)

    args.output.mkdir(parents=True)
    if args.sheets:
        for name, record in records.items():
            write_material(args.output / sources[name]["record"], record)
    else:
        path = args.output / "optics.npz"
        np.savez(path, **tables)
        digest = sha256(path.read_bytes()).hexdigest()
        expected = read(ROOT / "assets/scan/provenance.json")["scanner"]["optics_sha256"]
        print(path.name, digest, "reference" if digest == expected else "changed")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    inputs = parser.add_mutually_exclusive_group(required=True)
    inputs.add_argument("--sheets", type=Path, help="supplied PDFs to digitize into JSON records")
    inputs.add_argument(
        "--measurements", type=Path, help="external JSON records to pack with the library"
    )
    parser.add_argument("--output", type=Path, required=True, help="fresh destination directory")
    args = parser.parse_args(argv)
    try:
        prepare(args)
    except (ImportError, OSError, ValueError, KeyError, TypeError, IndexError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
