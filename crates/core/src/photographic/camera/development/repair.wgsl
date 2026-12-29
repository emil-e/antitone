struct Repair {
    input: vec4u,
    output: vec4u,
    pattern: vec4u,
    balance: vec4f,
}
@group(0) @binding(0)
var<uniform> args: Repair;
@group(0) @binding(1)
var<storage, read> camera: array<vec4f>;
@group(0) @binding(2)
var<storage, read_write> repaired: array<vec4f>;

fn measured(p: vec2u) -> u32 {
    let n = args.pattern.w;
    let phase = (p.y % n) * n + p.x % n;
    return (args.pattern[phase / 16u] >> (2u * (phase % 16u))) & 3u;
}

@compute @workgroup_size(64)
fn repair(@builtin(global_invocation_id) id: vec3u, @builtin(num_workgroups) n: vec3u) {
    let i = id.x + id.y * n.x * 64u;
    if i >= args.output.z * args.output.w {
        return;
    }
    let p = args.output.xy + vec2u(i % args.output.z, i / args.output.z);
    let at = p - args.input.xy;
    let centre = camera[at.y * args.input.z + at.x];
    repaired[i] = vec4f(centre.rgb, 0.);

    // Every site contributes its own measured threshold, not three inferred
    // clipping decisions. The sign survives gains both above and below one.
    var hits = vec3f();
    var samples = vec3f();
    var levels = vec3f();
    var sum = vec3f();
    var count = 0.;
    let start = max(at, vec2u(1)) - 1u;
    let end = min(at + 2u, args.input.zw);
    for(var y = start.y; y < end.y; y++) {
        for(var x = start.x; x < end.x; x++) {
            let pixel = camera[y * args.input.z + x];
            let c = measured(vec2u(x, y) + args.input.xy);
            hits[c] += select(0., 1., pixel.w < 0.);
            samples[c] += 1.;
            levels[c] += abs(pixel.w);
            sum += pixel.rgb;
            count += 1.;
        }
    }
    if all(hits == vec3f(0.)) {
        return;
    }

    let support = max(samples, vec3f(1.));
    var white = levels / support;
    white[measured(p)] = abs(centre.w);
    let band = 0.06 * max(hits, vec3f(1.)) / support;
    let ratio = centre.rgb / max(white, vec3f(1e-12));
    let weight = select(
            vec3f(0.),
            clamp(1. + (ratio - 1.) / band, vec3f(0.), vec3f(1.)),
            hits > vec3f(0.),
        );

    let gain = args.balance.rgb;
    let mean = sum * gain / count;
    let root = sign(mean) * pow(abs(mean), vec3f(1. / 3.));
    let opposed = (root.yzx + root.zxy) * 0.5;
    let estimate = select(opposed * opposed * opposed, mean.yzx, mean.yzx == mean.zxy) / gain;

    // Use the last channel to clip as a neutral floor only to the extent
    // that both of the others are lost.
    let balanced = white * gain;
    var anchor = select(0u, 1u, balanced.y > balanced.x);
    if balanced.z > balanced[anchor] {
        anchor = 2u;
    }
    let joint = min(weight[(anchor + 1u) % 3u], weight[(anchor + 2u) % 3u]);
    var neutral = joint * (centre[anchor] * gain[anchor] / gain - centre.rgb);
    neutral[anchor] = 0.;
    let lift = max(weight * (estimate - centre.rgb), neutral);
    repaired[i] = vec4f(centre.rgb + max(lift, vec3f(0.)), 0.);
}
