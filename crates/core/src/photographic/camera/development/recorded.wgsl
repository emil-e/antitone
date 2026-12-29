struct Parameters {
    input: vec4u,
    output: vec4u,
    raster: vec2u,
    maximum: u32,
    mosaic: u32,
    phase: u32,
    radius: u32,
    listed: u32,
    padding: u32,
}

@group(0) @binding(0)
var<uniform> params: Parameters;
@group(0) @binding(1)
var<storage, read> source: array<vec4f>;
@group(0) @binding(2)
var<storage, read_write> corrected: array<vec4f>;
@group(0) @binding(3)
var<storage, read> defects: array<u32>;

fn output_cell(index: u32) -> vec2u {
    return params.output.xy + vec2u(index % params.output.z, index / params.output.z);
}

fn packed_cell(cell: vec2u) -> vec4f {
    let q = cell - params.input.xy;
    return source[q.y * params.input.z + q.x];
}

// Odd extents duplicate the final site in the unused lanes. Only real
// measurements are eligible donors.
fn site(cell: vec2u, lane: u32) -> vec2u {
    return min(2u * cell + vec2u(lane % 2u, lane / 2u), params.raster - 1u);
}

fn gained(value: f32, position: vec2u, plane: u32) -> f32 {
    return floor(min(value * gain_at(position, plane), f32(params.maximum)) + 0.5);
}

@compute @workgroup_size(64)
fn apply_gain(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let index = id.x + id.y * groups.x * 64u;
    if index >= params.output.z * params.output.w {
        return;
    }
    let cell = output_cell(index);
    var values = packed_cell(cell);
    if params.mosaic != 0u {
        for(var lane = 0u; lane < 4u; lane++) {
            values[lane] = gained(values[lane], site(cell, lane), 0u);
        }
    } else {
        for(var plane = 0u; plane < 3u; plane++) {
            values[plane] = gained(values[plane], cell, plane);
        }
    }
    corrected[index] = values;
}

fn measurement(p: vec2u) -> f32 {
    return packed_cell(p / 2u)[(p.y % 2u) * 2u + p.x % 2u];
}

fn defective(p: vec2u, value: f32) -> bool {
    if params.listed == 0u {
        return value == f32(defects[0]);
    }
    let q = p - 2u * params.input.xy;
    let bit = q.y * (2u * params.input.z) + q.x;
    return (defects[bit / 32u] & (1u << (bit % 32u))) != 0u;
}

fn restored(p: vec2u) -> f32 {
    let original = measurement(p);
    if !defective(p, original) {
        return original;
    }

    // DNG phases 0 and 3 put green at the origin. Green can borrow
    // diagonally; red and blue must stay on their own two-site grid.
    let green_origin = params.phase == 0u || params.phase == 3u;
    let green = ((p.x + p.y) % 2u == 0u) == green_origin;
    let radius = i32(params.radius);
    var nearest = select(4, 2, green);
    if params.listed != 0u {
        nearest = 2 * radius * radius;
    }

    // Average the closest healthy shell from a single snapshot. Lists
    // can search past a cluster; marker repair uses only direct neighbours.
    var sum = 0.;
    var count = 0u;
    for(var y = -radius; y <= radius; y++) {
        for(var x = -radius; x <= radius; x++) {
            let distance = x * x + y * y;
            if distance == 0 || distance > nearest || ((x + y) & 1) != 0
                || (!green && (x & 1) != 0) {
                continue;
            }
            let q = vec2u(vec2i(p) + vec2i(x, y));
            if any(q >= params.raster) {
                continue;
            }
            let value = measurement(q);
            if defective(q, value) {
                continue;
            }
            if distance < nearest {
                nearest = distance;
                sum = 0.;
                count = 0u;
            }
            sum += value;
            count++;
        }
    }
    if count == 0u {
        return original;
    }
    return floor(sum / f32(count) + 0.5);
}

@compute @workgroup_size(64)
fn repair(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) groups: vec3u) {
    let index = id.x + id.y * groups.x * 64u;
    if index >= params.output.z * params.output.w {
        return;
    }
    let cell = output_cell(index);
    var values: vec4f;
    for(var lane = 0u; lane < 4u; lane++) {
        values[lane] = restored(site(cell, lane));
    }
    corrected[index] = values;
}
