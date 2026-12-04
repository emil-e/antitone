/// Recover the lower-contrast body of a compact mark on an even field. A short
/// high-pass background can cancel the interior of a broad, translucent speck.
/// If the grown region escapes the neighbourhood, keep the original fit.
pub(super) fn extend(
    summed: &[f64],
    w: usize,
    h: usize,
    peak: usize,
    selected: &mut [bool],
    min: &mut [usize; 2],
    max: &mut [usize; 2],
) {
    const OUTER: i32 = 52;
    const LIMIT: i32 = 40;
    let (cx, cy) = ((peak % w) as i32, (peak / w) as i32);
    if cx < OUTER + 2
        || cy < OUTER + 2
        || cx + OUTER + 2 >= w as i32
        || cy + OUTER + 2 >= h as i32
        || (0..2).any(|axis| max[axis] - min[axis] < 7 || max[axis] - min[axis] > 64)
    {
        return;
    }
    let mean = |x: i32, y: i32| {
        let a = (y - 2) as usize * (w + 1) + (x - 2) as usize;
        let b = a + 5 * (w + 1);
        ((summed[b + 5] - summed[b] - summed[a + 5] + summed[a]) / 25.) as f32
    };
    let mut ring = Vec::new();
    for dy in -OUTER..=OUTER {
        for dx in -OUTER..=OUTER {
            if (42 * 42..=OUTER * OUTER).contains(&(dx * dx + dy * dy)) {
                ring.push(mean(cx + dx, cy + dy));
            }
        }
    }
    let n = ring.len() / 2;
    let base = *ring.select_nth_unstable_by(n, f32::total_cmp).1;
    for v in &mut ring {
        *v = (*v - base).abs();
    }
    let scatter = *ring.select_nth_unstable_by(n, f32::total_cmp).1 * 1.4826;
    let threshold = (3.5 * scatter).max(0.08 * (base - mean(cx, cy))).max(0.012);
    if base - mean(cx, cy) < threshold {
        return;
    }
    let mut stack = vec![(0, 0)];
    let mut grown = Vec::new();
    let mut seen = [[false; 83]; 83];
    while let Some((dx, dy)) = stack.pop() {
        let visited = &mut seen[(dy + 41) as usize][(dx + 41) as usize];
        if *visited {
            continue;
        }
        *visited = true;
        let x = cx + dx;
        let y = cy + dy;
        if base - mean(x, y) < threshold {
            continue;
        }
        if dx * dx + dy * dy >= LIMIT * LIMIT {
            return;
        }
        grown.push((x as usize, y as usize));
        for v in dy - 1..=dy + 1 {
            for u in dx - 1..=dx + 1 {
                stack.push((u, v));
            }
        }
    }
    for (x, y) in grown {
        selected[y * w + x] = true;
        min[0] = min[0].min(x);
        min[1] = min[1].min(y);
        max[0] = max[0].max(x);
        max[1] = max[1].max(y);
    }
}
