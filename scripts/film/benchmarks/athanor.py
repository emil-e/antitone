"""Read the pinned Athanor 2027 measurements (Paulo Cunha Martins – Alchemy Color).

CC BY-SA 4.0. See studies/spectral-reconstruction and studies/interlayer-inhibition
for resampling and frame selection.
"""

from hashlib import sha256
from io import BytesIO

import numpy as np

CHARTS = {
    "HR-1": (
        "charts/HR-1_i1Pro3_M0.cgats.txt",
        "1a050ebf49c8656f7078839fa176a6cc09bdfc2fcc9d8d01b98e01cae63eae52",
    ),
    "SG": (
        "charts/ColorChecker_SG_i1Pro3_M0.cgats.txt",
        "cecfe8a510d69f04b7e15a338bcc20432a9fc874c173f63f5695108eaa04d9f9",
    ),
}
LAMPS = {
    "GE": (
        "illuminants/GE_tungsten_2580K.cgats.txt",
        "92fc16b4336e6c8ef446bb78efadb808ac7c0087c9f083dec470889c5d4348e4",
    ),
    "LED": (
        "illuminants/Yujiled_D50_LED.cgats.txt",
        "d2dc32321a330a66707b8f9b8538c5164593c4a774a1064b84adc8fbbe0964be",
    ),
}
WAVELENGTHS = np.arange(380, 781, 5)
_GOLD_SG = "e75a9767f5aac60a125f2aca2eaa33d7eb5af9065e26461309a75940584cf306"

# Freeze registrations across model and profile changes. Indices into D are
# zero-based; gold_led_sg07 supplies a replacement, not a second exposure.
SERIES = {
    ("gold_200", "SG", "LED"): [
        ("gold_led_sg", [0], _GOLD_SG),
        ("gold_led_sg07", [0], "47056cd21936da15511791edb6a32fb72e1ffd1fe64536fbc58b93bf1a46dc84"),
        ("gold_led_sg", [2, 3], _GOLD_SG),
    ],
    ("gold_200", "HR-1", "LED"): [
        (
            "gold_hr1",
            [3, 4, 5, 6],
            "153648b76d3940ddfed56217ad49a95a1e4deaa0c01a86418c297d2a85ef1f74",
        ),
    ],
    ("gold_200", "SG", "D55"): [
        (
            "gold_day_sg",
            [0, 1, 2, 3],
            "5227517acbb587e47022e54b06930884489fca7208a7c8201f22ada53c5f7f8b",
        ),
        ("gold323", [0], "a76606fb39a43482758c892a6b5d37d32e81ec1218ac14a3dd4872b0f7c255e7"),
    ],
    ("portra_400", "HR-1", "LED"): [
        ("portra_hr1", [1, 2], "330c1033766f83b03199862ab69700ee99504527ea72d9ef78f50e0a0ae40ea5"),
    ],
    ("portra_400", "SG", "GE"): [
        (
            "portra_a_sg",
            [0, 1, 2],
            "72122bd9d994c501de2926fa28c47f3dd3f8b15ce3af9802f5c3bf9ae34c3d59",
        ),
    ],
    ("ultramax_400", "SG", "LED"): [
        ("um_sg", [0], "e1b2edff0270a3e914f9185e56a812759ab0e560813e393667a4575654bea317"),
    ],
    ("ultramax_400", "HR-1", "LED"): [
        (
            "ultramax_hr1",
            [0, 1],
            "e8065326eef7e83b2b18e7d461fa9f4df152af6e5a9abc2e9504070dd8e45b70",
        ),
    ],
}


def checked(path, digest):
    data = path.read_bytes()
    if sha256(data).hexdigest() != digest:
        raise ValueError(f"{path}: expected the pinned Athanor 2027 measurement")
    return data


def readings(root, source):
    relative, digest = source
    data = checked(root / "data" / relative, digest)
    lines = data.decode("ascii").splitlines()
    fields = lines[lines.index("BEGIN_DATA_FORMAT") + 1].split()
    records = lines[lines.index("BEGIN_DATA") + 1 : lines.index("END_DATA")]
    rows = np.array([line.split() for line in records])
    return dict(zip(fields, rows.T, strict=True))


def _cgats(root, source, prefix):
    fields = readings(root, source)
    bands = np.arange(380, 731, 10)
    values = np.column_stack([fields[f"{prefix}{nm}"] for nm in bands]).astype(float)
    spectra = [np.interp(WAVELENGTHS, bands, row) for row in values]
    return fields, np.array(spectra)


def chart(root, name):
    """Patch names, file D50 chroma and 380:5:780 reflectance, in measurement order."""
    fields, spectra = _cgats(root, CHARTS[name], "SPECTRAL_NM")
    return fields["SAMPLE_NAME"], fields["LAB_C"].astype(float), spectra


def lamp(root, name):
    """Measured relative power; hold the bulb tail, decay the LED beyond 730 nm."""
    _, spectra = _cgats(root, LAMPS[name], "nm")
    (power,) = spectra
    if name == "LED":
        power *= np.exp(-np.maximum(WAVELENGTHS - 730, 0) / 25)
    return power


def frames(root, series, names):
    """Camera densities in series order, with patches aligned by name."""
    for stem, indices, digest in series:
        data = checked(root / "data/film_patches" / f"{stem}.npz", digest)
        with np.load(BytesIO(data), allow_pickle=False) as archive:
            positions = {name: index for index, name in enumerate(archive["names"])}
            order = [positions[name] for name in names]
            yield from archive["D"][indices][:, order].astype(float)
