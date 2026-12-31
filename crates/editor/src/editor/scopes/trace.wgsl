override BINS: u32;

@group(0) @binding(0)
var<storage, read> trace: array<vec4f>;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @interpolate(flat)
    @location(1) channel: u32,
}

@vertex
fn vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) channel: u32) -> Vertex {
    let xy = array<vec2f, 3>(vec2f(-1., -1.), vec2f(3., -1.), vec2f(-1., 3.))[i];
    let uv = vec2f(xy.x * .5 + .5, .5 - xy.y * .5);
    return Vertex(vec4f(xy, 0., 1.), uv, channel);
}

// Keep the photographic hue while density supplies the brightness. Limit
// saturation and compensate darker hues so blue traces stay legible.
fn tint(linear: vec3f) -> vec3f {
    let light = saturate(linear);
    let rgb = select(
            1.055 * pow(light, vec3f(1. / 2.4)) - .055,
            12.92 * light,
            light <= vec3f(.0031308),
        );
    let peak = max(rgb.r, max(rgb.g, rgb.b));
    let span = peak - min(rgb.r, min(rgb.g, rgb.b));
    let colour = 1. - (peak - rgb) * min(1.55 / (peak + .07), .72 / max(span, .001));
    return colour * inverseSqrt(dot(colour, vec3f(.2126, .7152, .0722)));
}

const RGB = 0u;
const LUMA = 1u;
const WARMTH = 2u;
const TINT = 3u;
const SCENE_VECTOR = 5u;

@fragment
fn fragment(input: Vertex) -> @location(0) vec4f {
    let channel = input.channel / 2u;
    let monochrome = (input.channel & 1u) != 0u;
    let plane = select(0u, BINS * BINS, channel == LUMA || channel == TINT);
    let position = input.uv * f32(BINS);
    let xy = min(vec2u(max(position, vec2f(0.))), vec2u(BINS - 1u));
    var bin = trace[plane + xy.y * BINS + xy.x];

    // Keep the strongest bin and its own colour. Sampling just the pixel
    // centre can miss an entire thin distribution in a short Balance row.
    let half_pixel = .5 * fwidth(position);
    let balance = channel == WARMTH || channel == TINT;
    if balance {
        let start = vec2u(max(floor(position - half_pixel), vec2f(0.)));
        let end = min(vec2u(ceil(position + half_pixel)), vec2u(BINS));
        for(var y = start.y; y < end.y; y++) {
            for(var x = start.x; x < end.x; x++) {
                let sample = trace[plane + y * BINS + x];
                if sample.a > bin.a {
                    bin = sample;
                }
            }
        }
    }

    var rgb = bin.rgb;
    if channel != RGB {
        var intensity = bin.a;
        if balance || channel == SCENE_VECTOR {
            // Scene colour spreads over more bins. Lift sparse traces
            // while keeping empty bins black and full density at white.
            intensity = 2. * intensity / (1. + intensity);
        }
        rgb = vec3f(intensity);
        if !monochrome {
            rgb *= tint(bin.rgb);
        }
    }
    return vec4f(clamp(rgb, vec3f(.025), vec3f(1.)), 1.);
}
