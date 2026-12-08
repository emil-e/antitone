use super::RepairMask;

const PAD: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub enum Outline {
    Circle { source_radius: f32 },
    Contours(Vec<Vec<[f64; 2]>>),
}

impl Outline {
    pub(super) fn from_mask(mask: Option<&RepairMask>) -> Self {
        let paths = mask.map(around).unwrap_or_default();
        if paths.is_empty() {
            Self::Circle {
                source_radius: PAD as f32,
            }
        } else {
            Self::Contours(paths)
        }
    }
}

/// Outer perimeters of the mask dilated by a source-pixel disk.
fn around(mask: &RepairMask) -> Vec<Vec<[f64; 2]>> {
    let [ox, oy] = mask.origin();
    let [mw, mh] = mask.size().map(|n| n as usize);
    let border = PAD + 1;
    let w = mw + 2 * border;
    let h = mh + 2 * border;
    let mut rows = vec![0i32; w * h];
    let radii = std::array::from_fn::<_, 49, _>(|i| (PAD * PAD - i.abs_diff(PAD).pow(2)).isqrt());
    let bits = mask.bits();
    for (y, row) in bits.chunks_exact(mw).enumerate() {
        let mut x = 0;
        while x < mw {
            if !row[x] {
                x += 1;
                continue;
            }
            let start = x;
            while x < mw && row[x] {
                x += 1
            }
            for (dy, &dx) in radii.iter().enumerate() {
                let off = (y + 1 + dy) * w + border;
                rows[off + start - dx] += 1;
                rows[off + x + dx] -= 1;
            }
        }
    }
    for row in rows.chunks_exact_mut(w) {
        let mut sum = 0;
        for n in row {
            sum += *n;
            *n = sum;
        }
    }
    // Clockwise cell edges keep the marked pixel on the right. At diagonal contacts
    // keep walking the same component. Counterclockwise paths surround holes.
    let pitch = w + 1;
    let mut edges = vec![0u8; pitch * (h + 1)];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let k = y * w + x;
            if rows[k] == 0 {
                continue;
            }
            let a = y * pitch + x;
            for (neighbor, vertex, dir) in [
                (k - w, a, 0),
                (k + 1, a + 1, 1),
                (k + w, a + pitch + 1, 2),
                (k - 1, a + pitch, 3),
            ] {
                if rows[neighbor] == 0 {
                    edges[vertex] |= 1 << dir;
                }
            }
        }
    }
    let mut paths = Vec::new();
    for start in 0..edges.len() {
        while edges[start] != 0 {
            let mut path = Vec::new();
            let mut area = 0i64;
            let mut v = start;
            let mut d = edges[v].trailing_zeros() as u8;
            loop {
                let x = (v % pitch) as i64;
                let y = (v / pitch) as i64;
                edges[v] &= !(1 << d);
                let (next, cell, da) = match d {
                    0 => (v + 1, [x, y], -y),
                    1 => (v + pitch, [x - 1, y], x),
                    2 => (v - 1, [x - 1, y - 1], y),
                    _ => (v - pitch, [x, y - 1], -x),
                };
                area += da;
                if path.last() != Some(&cell) {
                    path.push(cell);
                }
                v = next;
                if v == start {
                    break;
                }
                d = [(d + 1) % 4, d, (d + 3) % 4]
                    .into_iter()
                    .find(|k| edges[v] & (1 << k) != 0)
                    .expect("dilation boundary closes");
            }
            if area <= 0 {
                continue;
            }
            if path.last() == path.first() {
                path.pop();
            }
            let n = path.len();
            let mut corners = Vec::new();
            for k in 0..n {
                let [a, b, c] = [path[(k + n - 1) % n], path[k], path[(k + 1) % n]];
                if (b[0] - a[0]) * (c[1] - b[1]) != (b[1] - a[1]) * (c[0] - b[0]) {
                    corners.push([
                        b[0] as f64 + f64::from(ox) - border as f64 + 0.5,
                        b[1] as f64 + f64::from(oy) - border as f64 + 0.5,
                    ]);
                }
            }
            corners.reverse();
            let first = (0..corners.len())
                .min_by_key(|i| ((corners[*i][1] * 2.) as i64, (corners[*i][0] * 2.) as i64))
                .unwrap();
            corners.rotate_left(first);
            paths.push(simplify(&corners));
        }
    }
    paths.reverse();
    paths
}
// Start a closed Douglas–Peucker fit from a far-separated pair on the perimeter.
fn simplify(p: &[[f64; 2]]) -> Vec<[f64; 2]> {
    const EPS2: f64 = 0.8 * 0.8;
    let n = p.len();
    let dist = |a: usize, b: usize| {
        let [x, y] = p[a % n];
        let [u, v] = p[b % n];
        (x - u).powi(2) + (y - v).powi(2)
    };
    let mut a = 0;
    let mut b = 0;
    for _ in 0..3 {
        a = b;
        let mut max = 0.;
        for j in 1..n {
            let d = dist(a, a + j);
            if d > max {
                max = d;
                b = (a + j) % n;
            }
        }
    }
    let mid = if b < a { b + n } else { b };
    let mut stack = vec![(mid, a + n), (a, mid)];
    let mut poly = vec![];
    while let Some((lo, hi)) = stack.pop() {
        let [x, y] = p[lo % n];
        let [u, v] = p[hi % n];
        let (dx, dy) = (u - x, v - y);
        let mut max = 0.;
        let mut split = lo;
        for j in lo + 1..hi {
            let [px, py] = p[j % n];
            let d = ((px - x) * dy - (py - y) * dx).abs();
            if d > max {
                max = d;
                split = j;
            }
        }
        if max * max <= EPS2 * (dx * dx + dy * dy) {
            poly.push([x, y]);
        } else {
            stack.push((split, hi));
            stack.push((lo, split));
        }
    }
    // Discard isolated near-collinear diagonal vertices after the split pass.
    let mut skip = false;
    let len = poly.len();
    let mut result = Vec::with_capacity(len);
    for i in 0..len {
        let [x, y] = poly[i];
        let [a, b] = poly[(i + len - 1) % len];
        let [c, d] = poly[(i + 1) % len];
        let (dx, dy) = (c - a, d - b);
        if !skip
            && dx != 0.
            && dy != 0.
            && ((x - a) * dy - (y - b) * dx).powi(2) <= 0.5 * EPS2 * (dx * dx + dy * dy)
            && (x - a) * (c - x) + (y - b) * (d - y) >= 0.
        {
            skip = true;
            continue;
        }
        result.push([x, y]);
        skip = false;
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clearance_is_in_source_pixels_even_at_the_frame_edge() {
        let m = RepairMask::new([0, 5], [1, 1], vec![true]).unwrap();
        let rings = around(&m);
        assert_eq!(rings.len(), 1);
        for p in [[-23.5, 5.5], [24.5, 5.5], [0.5, -18.5], [0.5, 29.5]] {
            assert!(rings[0].contains(&p));
        }
        assert_eq!(m.marked_pixels(), 1);
    }
}
