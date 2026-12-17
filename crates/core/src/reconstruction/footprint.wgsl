// Cell-area weights, shared by source acquisition and reference reconstruction.
fn cross(a: vec2f, b: vec2f) -> f32 {
    return a.x * b.y - a.y * b.x;
}

// Interpolate from the nearer endpoint. Extrapolating back from the far end
// can turn a near miss at a cell corner into a contribution carrying flags.
fn crossing(x: vec4f, y: vec4f, slope: vec4f, at: vec4f) -> vec4f {
    let a = at - y;
    let b = at - y.yzwx;
    return select(x + slope * a, x.yzwx + slope * b, abs(a) > abs(b));
}

// Green's theorem: integrate clamp(x, 0, width) dy around the footprint, restricted
// to the cell's y interval. Each lane is one directed edge, not a sample. This
// integral also works for a perspective footprint given its four ordered corners.
fn integrated_area(x: vec4f, y: vec4f, size: vec2f) -> f32 {
    let next_x = x.yzwx;
    let next_y = y.yzwx;
    let clipped = clamp(y, vec4f(0.), vec4f(size.y));
    let height = clipped.yzwx - clipped;

    // Horizontal and wholly exterior edges have zero signed height.
    let dy = next_y - y;
    let slope = (next_x - x) / select(dy, vec4f(1.), height == vec4f(0.));
    let a = crossing(x, y, slope, clipped);
    let b = crossing(x, y, slope, clipped.yzwx);
    let left = min(a, b);
    let right = max(a, b);

    // When only the right boundary cuts the strip, measure from that boundary.
    // Otherwise subtracting two nearly full widths can lose a thin triangle
    // entirely, including the sample's flags.
    let width = vec4f(size.x);
    let inactive = height == vec4f(0.);
    let from_right = all((left >= vec4f(0.)) | inactive) && any(right > width);
    let low = select(left, width - right, from_right);
    let high = select(right, width - left, from_right);

    // Average the clamped linear ramp along the edge. Above its minimum it
    // contributes a triangle followed by a plateau. Vertical edges are constant.
    let base = clamp(low, vec4f(0.), width);
    let top = clamp(high, vec4f(0.), width);
    let rise = top - base;
    let run = select(high - low, vec4f(1.), high == low);
    let mean = base + rise * ((high - top) + 0.5 * rise) / run;
    return min(abs(dot(height, mean)), size.x * size.y);
}

fn box_area(origin: vec2f, dx: vec2f, dy: vec2f, size: vec2f) -> f32 {
    let low = origin + min(dx, vec2f(0.)) + min(dy, vec2f(0.));
    let high = origin + max(dx, vec2f(0.)) + max(dy, vec2f(0.));
    if any(low >= size) || any(high <= vec2f(0.)) {
        return 0.;
    }
    if (dx.y == 0. && dy.x == 0.) || (dx.x == 0. && dy.y == 0.) {
        let extent = min(high, size) - max(low, vec2f(0.));
        return extent.x * extent.y;
    }

    // Work near zero on the side closest to the footprint centre. Reflecting
    // either axis can reverse the winding, but not the absolute area.
    let reflect_axis = 2. * origin + dx + dy > size;
    let start = select(origin, size - origin, reflect_axis);
    let u = select(dx, -dx, reflect_axis);
    let v = select(dy, -dy, reflect_axis);
    let opposite = start + u + v;
    return integrated_area(
            vec4f(start.x, start.x + u.x, opposite.x, start.x + v.x),
            vec4f(start.y, start.y + u.y, opposite.y, start.y + v.y),
            size,
        );
}

fn overlap(start: vec2f, cell: vec2f, dx: vec2f, dy: vec2f) -> f32 {
    return box_area(start - cell, dx, dy, vec2f(1.));
}

// Only real image edges extend. Enlarge those cells just enough to include the
// exterior part of this footprint, keeping all coordinates local to the cell.
fn extended_overlap(
    start: vec2f,
    cell: vec2f,
    dx: vec2f,
    dy: vec2f,
    source_low: vec2f,
    source_high: vec2f,
) -> f32 {
    let local = start - cell;
    let low = local + min(dx, vec2f(0.)) + min(dy, vec2f(0.));
    let high = local + max(dx, vec2f(0.)) + max(dy, vec2f(0.));
    let cell_low = select(vec2f(0.), min(vec2f(0.), low), cell == source_low);
    let cell_high = select(vec2f(1.), max(vec2f(1.), high), cell + vec2f(1.) == source_high);
    return box_area(local - cell_low, dx, dy, cell_high - cell_low);
}
