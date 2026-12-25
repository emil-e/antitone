"""Reconstruct incident light for the named colour-negative exposure tables.

Material prior: Athanor 2027, Paulo Cunha Martins – Alchemy Color, CC BY-SA 4.0.
The spectrum, including its nonnegative colour match, is independent of the film.
"""

import numpy as np
from scipy.interpolate import RegularGridInterpolator
from scipy.spatial import ConvexHull, cKDTree

CAT16 = np.array(
    [
        [0.401288, 0.650173, -0.051461],
        [-0.250268, 1.204414, 0.045854],
        [-0.002079, 0.048952, 0.953127],
    ]
)


def chromaticity(xyz):
    return xyz[..., :2] / xyz.sum(axis=-1, keepdims=True)


def uv(xyz):
    """CIE 1960 coordinates for measuring proximity to the daylight family."""
    return xyz[:, :2] * [4, 6] / (xyz @ [1, 15, 3])[:, None]


def grid(size):
    # Inverse of the triangular xy address used by the photographic baker.
    u, v = np.meshgrid(*[np.linspace(0, 1, size)] * 2, indexing="ij")
    x = 1 - np.sqrt(u.ravel())
    y = v.ravel() * np.sqrt(u.ravel())
    return np.column_stack([x, y, 1 - x - y])


def inverse_radius(vertices, white, rays):
    # The hull is the intersection of half planes n·p + b <= 0. Relative to
    # white, the tightest one in a direction sets that ray's radial limit.
    planes = ConvexHull(vertices).equations
    normals = planes[:, :2]
    limits = -planes[:, 2] - normals @ white
    return (rays @ (normals / limits[:, None]).T).max(axis=1)


def map_gamut(nodes, white, observer):
    """Keep XYZ sum and roll off xy distance against a broad-band boundary."""
    wavelength = np.arange(380, 781, 5)
    centres = np.arange(420, 651, 5)
    bands = np.exp(-0.5 * ((wavelength - centres[:, None]) / 22) ** 2)
    hull = chromaticity(bands @ observer)
    angle = np.arange(4096) * (2 * np.pi / 4096)
    directions = np.column_stack([np.cos(angle), np.sin(angle)])
    radius = inverse_radius(hull, white, directions)
    # Average small rotations without shrinking the first harmonic.
    freq = np.arange(len(angle) // 2 + 1)
    kernel = np.exp(-0.5 * (freq**2 - 1) * np.deg2rad(6) ** 2)
    smooth = np.fft.irfft(np.fft.rfft(radius) * kernel)
    delta = nodes[:, :2] - white
    theta = np.arctan2(delta[:, 1], delta[:, 0])
    r = np.linalg.norm(delta, axis=1) * np.interp(theta, angle, smooth, period=2 * np.pi)
    outer = r > 0.92
    scale = (1 - 0.08 * np.exp((0.92 - r[outer]) / 0.08)) / r[outer]
    result = nodes.copy()
    result[outer, :2] = white + delta[outer] * scale[:, None]
    result[outer, 2] = 1 - result[outer, :2].sum(axis=1)
    return result


def material_prior(target, white, d65, observer, table):
    # Athanor is indexed under D65. Roll off only the seed address to avoid
    # its outer line-spectrum region. The actual target is unchanged.
    adaptation = np.linalg.solve(CAT16, ((CAT16 @ d65) / (CAT16 @ white))[:, None] * CAT16)
    origin = chromaticity(d65)
    vec = chromaticity(target @ adaptation.T) - origin
    # The Athanor rim follows the spectral locus (through 700 nm) and the
    # closing purple line, not the convex broad-band boundary of map_gamut.
    locus = chromaticity(observer[:65])
    r = np.zeros(len(vec))

    def cross(a, b):
        return a[..., 0] * b[..., 1] - a[..., 1] * b[..., 0]

    for start, end in zip(locus, np.roll(locus, -1, axis=0)):
        edge = end - start
        denominator = cross(vec, edge)
        position = cross(start - origin, vec) / np.where(denominator == 0, np.inf, denominator)
        hit = (position >= 0) & (position <= 1)
        r[hit] = np.maximum(r[hit], denominator[hit] / cross(start - origin, edge))
    edge = r > 0.8
    vec[edge] *= ((0.8 + 0.1 * np.tanh((r[edge] - 0.8) / 0.1)) / r[edge])[:, None]
    x, y = (origin + vec).T
    axis = np.linspace(0, 1, len(table))
    lookup = RegularGridInterpolator((axis, axis), table)
    return lookup(np.column_stack([(1 - x) ** 2, y / (1 - x)]))


def daylights(d55, basis):
    """CIE daylight series; pin the reference end to the catalogue illuminant."""
    t = np.geomspace(5500, 25000, 251)
    x = np.where(
        t <= 7000,
        -4.607e9 / t**3 + 2.9678e6 / t**2 + 99.11 / t + 0.244063,
        -2.0064e9 / t**3 + 1.9018e6 / t**2 + 247.48 / t + 0.23704,
    )
    y = -3 * x * x + 2.87 * x - 0.275
    den = 0.0241 + 0.2562 * x - 0.7341 * y
    m1 = (-1.3515 - 1.7703 * x + 5.9114 * y) / den
    m2 = (0.03 - 31.4424 * x + 30.0717 * y) / den
    lights = np.column_stack([np.ones_like(x), m1, m2]) @ basis.T
    lights[0] = d55
    return lights


def light_prior(target, lights, observer):
    point = uv(target)
    locus = uv(lights @ observer)
    if len(lights) == 1:
        return np.linalg.norm(point - locus, axis=1), np.broadcast_to(lights, (len(point), 81))

    # Project onto the two segments adjoining the nearest daylight sample.
    _, nearest = cKDTree(locus).query(point)

    def segment(index):
        i = index.clip(0, len(lights) - 2)
        direction = locus[i + 1] - locus[i]
        offset = point - locus[i]
        t = ((direction * offset).sum(1) / (direction**2).sum(1)).clip(0, 1)[:, None]
        return np.linalg.norm(offset - t * direction, axis=1), lights[i] + t * (
            lights[i + 1] - lights[i]
        )

    left, a = segment(nearest - 1)
    right, b = segment(nearest)
    return np.minimum(left, right), np.where((left < right)[:, None], a, b)


def match(target, prior, observer):
    """Minimum relative-entropy adjustment of the XYZ-sum contribution per band."""
    basis = np.column_stack([np.ones(len(observer)), chromaticity(observer)])
    light = np.maximum(prior * (target[:, 1:2] / (prior @ observer)[:, 1:2]), 1e-12)
    for _ in range(192):
        residual = light @ observer - target
        if np.max(np.abs(residual)) < 1e-10:
            return light
        jacobian = np.einsum("nw,wj,wk->njk", light, observer, basis)
        step = np.linalg.solve(jacobian, residual[..., None])[..., 0] @ basis.T
        # Bound the Newton step in log space, never clip individual bands.
        light *= np.exp(-step / np.maximum(1, np.max(abs(step), axis=1, keepdims=True) / 2))
    raise ValueError("could not reconstruct a nonnegative spectrum for mapped XYZ")


def reconstruct(standards, table, illuminant):
    observer = standards[:, 1:4]
    d55, d65, tungsten = standards[:, 4:7].T
    lights = {"D55": daylights(d55, standards[:, 7:]), "T": tungsten[None, :]}[illuminant]
    reference = lights[0]
    white = reference @ observer
    white /= white[1]
    d65_xyz = d65 @ observer
    d65_xyz /= d65_xyz[1]
    target = map_gamut(grid(len(table)), chromaticity(white), observer)
    material = material_prior(target, white, d65_xyz, observer, table)
    distance, source = light_prior(target, lights, observer)
    weight = np.exp(-0.5 * (distance / 0.01) ** 2)[:, None]
    # Both estimates have the same XYZ, so changing their mixture preserves it.
    result = np.empty_like(material)
    for i in np.array_split(np.arange(len(target)), 20):
        reflected = match(target[i], material[i] * reference, observer)
        direct = match(target[i], source[i], observer)
        result[i] = (1 - weight[i]) * reflected + weight[i] * direct
    if not (np.all(result > 0) and np.max(abs(result @ observer - target)) < 1e-8):
        raise ValueError("invalid reconstructed light")
    return result.reshape(table.shape)
