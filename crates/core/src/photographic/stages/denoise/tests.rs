use super::*;
use crate::evaluation::{self, Grid, Region, Source};
use crate::photographic::test_inputs::noise;
use glam::Vec3;
use std::f32::consts::TAU;

const Y: Vec3 = Vec3::new(0.27222872, 0.67408177, 0.05368951);
const HUE: Vec3 = Vec3::new(Y.y, -Y.x, 0.);

struct Pixels {
    domain: Domain,
    pixel: fn(i32, i32) -> [f32; 4],
}

impl Source for Pixels {
    fn domain(&self) -> Domain {
        self.domain
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        assert!(self.domain.finite()?.contains_region(region));
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| (self.pixel)(x, y)))
            .collect())
    }
}

fn fixture(bounds: CellRegion, pitch: f64, pixel: fn(i32, i32) -> [f32; 4]) -> Value {
    evaluation::source(Arc::new(Pixels {
        domain: Domain {
            bounds: Some(bounds),
            grid: Grid::axis_aligned([0.; 2], [pitch; 2]),
        },
        pixel,
    }))
}

fn settings(scale: f64, luminance: f64, chroma: f64) -> FilmNoiseReduction {
    FilmNoiseReduction {
        scale,
        luminance,
        chroma,
    }
}

fn rgb(p: [f32; 4]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

fn alternating(i: i32) -> f32 {
    if i % 2 == 0 { 1. } else { -1. }
}

fn read(
    context: &evaluation::Context,
    queue: &crate::gpu::submission::Queue,
    root: Value,
    tile: [u32; 2],
    region: CellRegion,
) -> Vec<[f32; 4]> {
    let grid = root.domain().grid;
    let request = context
        .request(
            root,
            Region {
                bounds: region,
                grid,
            },
            Tiling { tile },
        )
        .unwrap();
    let mut pixels = vec![[f32::NAN; 4]; (region.width * region.height) as usize];
    context
        .read(
            queue,
            &request,
            || false,
            |part, block| {
                for (row, values) in block.chunks_exact(part.width as usize).enumerate() {
                    let offset = region.index([part.x, part.y + row as i32]);
                    pixels[offset..offset + values.len()].copy_from_slice(values);
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert!(pixels.iter().flatten().all(|v| v.is_finite()));
    pixels
}

#[test]
fn denoise_amounts_share_the_estimate_and_blend_in_linear_light() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([7, 5], [96, 72]);
    let input = fixture(bounds, 1., |x, y| {
        let light = 0.18 + 0.002 * noise(x, y);
        let tint = 0.003 * noise(y, x) + if x >= 70 { 0.15 } else { 0. };
        (Vec3::splat(light) + HUE * tint).extend(0.62).to_array()
    });
    assert!(input.same_definition(&apply(input.clone(), Default::default()).unwrap()));
    assert!(input.same_definition(&apply(input.clone(), settings(0., 0., 0.)).unwrap()));
    assert!(input.same_definition(&apply(input.clone(), settings(0., -0.5, -2.)).unwrap()));
    assert!(apply(input.clone(), settings(0., 1.5, 0.)).is_err());
    assert!(
        input
            .same_definition(&apply(input.clone(), settings(0., f64::NAN, f64::INFINITY)).unwrap())
    );
    let with = |l, c| apply(input.clone(), settings(1.2, l, c)).unwrap();
    let a = with(1., 0.);
    let b = with(0., 1.);
    let both = with(0.35, 0.65);
    let estimate = |value: &Value| value.inputs()[1].clone();
    assert!(estimate(&a).same_definition(&estimate(&with(0.5, 0.))));
    assert!(estimate(&b).same_definition(&estimate(&both)));
    assert!(!estimate(&a).same_definition(&estimate(&both)));
    for single in [&a, &b] {
        let blend = estimate(single);
        assert_eq!(blend.inputs().len(), 2);
        for endpoint in blend.inputs() {
            assert!(endpoint.inputs()[0].same_definition(&input));
        }
    }
    let nearby = apply(input.clone(), settings(1.225, 0.35, 0.65)).unwrap();
    let first = estimate(&both);
    let next = estimate(&nearby);
    assert!(!first.same_definition(&next));
    for (a, b) in first.inputs().iter().zip(next.inputs()) {
        assert!(a.same_definition(b));
    }
    let render = |v| read(&context, &queue, v, [41, 31], bounds);
    let original = render(input.clone());
    let luma = render(a);
    let chroma = render(b);
    let joint = render(with(1., 1.));
    let equal = render(with(0.5, 0.5));
    let more_chroma = render(both);
    let more_light = render(with(0.65, 0.35));
    assert_eq!(render(with(f64::MAX, -0.5)), luma);
    assert_eq!(render(with(-0.5, f64::MAX)), chroma);
    assert_eq!(render(with(f64::NAN, 1.)), chroma);
    for i in 0..original.len() {
        let orig = rgb(original[i]);
        let l = rgb(luma[i]) - orig;
        let c = rgb(chroma[i]) - orig;
        assert!((l.x - l.y).abs() < 5e-8 && (l.x - l.z).abs() < 5e-8);
        assert!(Y.dot(c).abs() < 5e-8);
        let joint_delta = rgb(joint[i]) - orig;
        assert!(Y.dot(joint_delta - l).abs() < 5e-8);
        for (result, change) in [
            (equal[i], 0.5 * joint_delta),
            (more_chroma[i], 0.35 * joint_delta + 0.30 * c),
            (more_light[i], 0.35 * joint_delta + 0.30 * l),
        ] {
            assert!((orig + change - rgb(result)).abs().max_element() < 1e-7);
            assert_eq!(original[i][3], result[3]);
        }
    }
    let contrast = |samples: &[[f32; 4]], at: [i32; 2], delta: [i32; 2], axis: Vec3| {
        axis.dot(
            rgb(samples[bounds.index(at)])
                - rgb(samples[bounds.index([at[0] + delta[0], at[1] + delta[1]])]),
        )
        .abs()
    };
    let rms = |pixels: &[[f32; 4]]| {
        (pixels
            .iter()
            .map(|p| (Y.dot(rgb(*p)) - 0.18).powi(2))
            .sum::<f32>()
            / pixels.len() as f32)
            .sqrt()
    };
    assert!(rms(&luma) < 0.4 * rms(&original));
    assert!(
        chroma
            .iter()
            .zip(&original)
            .any(|(a, b)| (rgb(*a) - rgb(*b)).abs().max_element() > 1e-4)
    );
    assert!(
        contrast(&chroma, [65, 24], [10, 0], HUE)
            > 0.90 * contrast(&original, [65, 24], [10, 0], HUE)
    );
}

#[test]
fn chroma_reduction_does_not_mottle_a_yellow_surface_with_only_brightness_grain() {
    // All three channels carry exactly the same fractional brightness variation.
    // Reconstructing colour at a different brightness makes bright grains pale.
    const YELLOW: Vec3 = Vec3::new(0.48, 0.34, 0.06);
    let bounds = CellRegion::new([0; 2], [256; 2]);
    let region = CellRegion::new([64; 2], [128; 2]);
    let source = fixture(bounds, 1., |x, y| {
        let grain = 1. + 0.12 * noise(x, y);
        (YELLOW * grain).extend(1.).to_array()
    });
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let render = |v| read(&context, &queue, v, [87, 67], region);
    let original = render(source.clone());
    let reference = YELLOW / Y.dot(YELLOW);
    for scale in [1., 1.2] {
        for (light, colour) in [(0., 1.), (0., 0.5), (0.25, 0.75), (0.5, 0.5)] {
            let result = render(apply(source.clone(), settings(scale, light, colour)).unwrap());
            let mut error = 0.;
            for (p, q) in original.iter().zip(&result) {
                let y = Y.dot(rgb(*q));
                if light == 0. {
                    assert!((y - Y.dot(rgb(*p))).abs() < 1e-7);
                }
                error += (rgb(*q) / y - reference).length_squared();
            }
            let rms = (error / result.len() as f32).sqrt();
            assert!(
                rms < 0.001,
                "scale {scale}, light {light}, colour {colour}: {rms}"
            );
        }
    }
}

#[test]
fn half_strength_fades_the_same_clumps_but_preserves_faint_periodic_detail() {
    fn grain(x: i32, y: i32) -> Vec3 {
        let clump = noise(x, y) + 0.5 * (noise(x + 1, y) + noise(x, y + 1));
        let tint = 0.004 * clump + 0.003 * noise(y, x);
        let blue = Vec3::new(0., -Y.z, Y.y);
        Vec3::splat(0.003 * clump) + HUE * tint + blue * (0.002 * clump + 0.003 * noise(x, -y))
    }
    fn detail(x: i32, y: i32) -> f32 {
        0.0007 * (TAU * (x + 2 * y) as f32 / 16.).cos()
    }
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([0; 2], [256; 2]);
    let flat = fixture(bounds, 1., |x, y| {
        (Vec3::splat(0.2) + grain(x, y)).extend(1.).to_array()
    });
    let textured = fixture(bounds, 1., |x, y| {
        (Vec3::splat(0.2 + detail(x, y)) + grain(x, y))
            .extend(1.)
            .to_array()
    });

    // Include intermediate pitches that interpolate between cached scales.
    for n in [128, 112, 96, 80, 64, 56] {
        let pitch = 128. / f64::from(n);
        let grid = Grid::axis_aligned([0.; 2], [pitch; 2]);
        let domain = Domain {
            bounds: Some(CellRegion::new([0; 2], [2 * n; 2])),
            grid,
        };
        let region = CellRegion::new([(n / 2) as i32; 2], [n; 2]);
        let render = |source: &Value| {
            let input = crate::reconstruction::reconstruct(source.clone(), domain).unwrap();
            let half = apply(input.clone(), settings(1., 0.5, 0.5)).unwrap();
            [input, half].map(|v| read(&context, &queue, v, [128; 2], region))
        };
        let [before, faded] = render(&flat);
        let [with_detail, filtered] = render(&textured);
        // Compare each pixel with the same grain at half amplitude. Equal RMS
        // alone would accept a different texture or a changed colour relationship.
        let mut error = Vec3::ZERO;
        let mut energy = Vec3::ZERO;
        let mut recovered = 0.;
        let mut injected = 0.;
        for i in 0..before.len() {
            let base = Vec3::splat(0.2);
            let original = rgb(before[i]) - base;
            let residual = rgb(faded[i]) - base - 0.5 * original;
            error += residual * residual;
            energy += original * original;
            let signal = Y.dot(rgb(with_detail[i]) - rgb(before[i]));
            recovered += signal * Y.dot(rgb(filtered[i]) - rgb(faded[i]));
            injected += signal * signal;
        }
        let relative_mse = error / energy;
        assert!(
            relative_mse.max_element() < 0.08_f32.powi(2),
            "pitch {pitch}: {relative_mse:?}"
        );
        let gain = recovered / injected;
        assert!(
            (0.9..=1.05).contains(&gain),
            "pitch {pitch}: detail gain {gain}"
        );
    }
}

#[test]
fn coarse_grain_fades_without_leaving_a_pattern_at_intermediate_frequencies() {
    // Smooth grain clumps over finer independent scanner noise. The two
    // scales leave a shoulder in the spectrum, not a periodic signal.
    fn texture(x: i32, y: i32) -> f32 {
        const WEIGHTS: [f32; 6] = [1., 5., 10., 10., 5., 1.];
        let mut clumps = 0.;
        for (i, u) in WEIGHTS.iter().enumerate() {
            for (j, v) in WEIGHTS.iter().enumerate() {
                clumps += u * v * noise(x + i as i32, y + j as i32);
            }
        }
        0.01 * (clumps / 1024. + 0.14 * noise(x + 1000, y))
    }

    // A weak repeat with a six-pixel period occupies the same band as the grain.
    fn detail(x: i32, y: i32) -> f32 {
        0.001 * (TAU * (x + 2 * y) as f32 / 14.).sin()
    }
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([0; 2], [256; 2]);
    let region = CellRegion::new([64; 2], [128; 2]);
    let render = |pixel| {
        let input = fixture(bounds, 1., pixel);
        let full = apply(input, settings(1.425, 1., 0.)).unwrap();
        read(&context, &queue, full, [128; 2], region)
    };
    let flat = render(|x, y| Vec3::splat(0.18 + texture(x, y)).extend(1.).to_array());
    let pattern = render(|x, y| {
        Vec3::splat(0.18 + texture(x, y) + detail(x, y))
            .extend(1.)
            .to_array()
    });

    let mut energy = 0.;
    let mut residual = 0.;
    let mut injected = 0.;
    let mut recovered = 0.;
    for y in region.y..region.bottom() {
        for x in region.x..region.right() {
            let i = region.index([x, y]);
            energy += texture(x, y).powi(2);
            residual += (flat[i][0] - 0.18).powi(2);
            injected += detail(x, y).powi(2);
            recovered += (pattern[i][0] - flat[i][0]) * detail(x, y);
        }
    }

    let remaining = (residual / energy).sqrt();
    let gain = recovered / injected;
    assert!(remaining < 0.10, "remaining grain fraction {remaining}");
    assert!(gain > 0.80, "detail gain {gain}");
}

#[test]
fn denoise_composed_shader_variants_validate_without_a_device() {
    let region = CellRegion::new([2, 3], [24, 19]);
    for pitch in [1., 256. / 192., 2., 256. / 96., 256. / 52., 32.] {
        let source = fixture(region, pitch, |_, _| {
            unreachable!("shader validation must not read pixels")
        });
        let result = apply(source, settings(2., 0.6, 0.8)).unwrap();
        let computes = evaluation::diagnostics::validate_compute_shaders(
            result,
            region,
            Tiling { tile: [32; 2] },
        )
        .unwrap();
        assert!(
            computes > 2,
            "validate the multipass raster kernels as well as the final blend"
        );
    }
}

#[test]
fn large_requests_use_aligned_corrections_with_bounded_aperture_support() {
    let bounds = CellRegion::new([12, 12], [8640, 5760]);
    let source = fixture(bounds, 1., |_, _| {
        unreachable!("planning must not read pixels")
    });
    let combined = apply(source, settings(4., 0.3, 1.)).unwrap();
    let view = CellRegion::new([123, 234], [3073, 1137]);
    let operation = combined.operation_as::<Finish>().unwrap();
    let tiling = Tiling { tile: [4096; 2] };
    let units = operation.work_units(view, tiling).unwrap();
    let endpoint = combined.inputs()[1]
        .operation_as::<spectral::Endpoint>()
        .unwrap();
    let mut covered = 0;
    for unit in units {
        assert!(bounds.contains_region(unit));
        assert_eq!((unit.x - bounds.x) % 256, 0);
        assert_eq!((unit.y - bounds.y) % 256, 0);
        assert_eq!([unit.width, unit.height], [256; 2]);
        assert_eq!(
            endpoint
                .work_units(unit, tiling)
                .unwrap()
                .collect::<Vec<_>>(),
            [unit]
        );
        assert_eq!(
            endpoint.reads(unit).unwrap(),
            [Read::new(0, unit.expanded([255; 2], Some(bounds)).unwrap())]
        );
        let width = unit.right().min(view.right()) - unit.x.max(view.x);
        let height = unit.bottom().min(view.bottom()) - unit.y.max(view.y);
        assert!(width > 0 && height > 0);
        covered += (width * height) as u32;
    }
    assert_eq!(covered, view.width * view.height);
}

#[test]
fn denoise_crops_and_unit_cuts_do_not_change_the_spectral_lattice() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let sample = |x: i32, y: i32| {
        let light = 0.24 + 0.008 * (x as f32 / 5. + y as f32 / 11.).sin();
        let tint = 0.009 * (x as f32 / 4. - y as f32 / 6.).cos();
        (Vec3::splat(light) + tint * HUE)
            .extend((x % 32) as f32 / 32.)
            .to_array()
    };
    // Shift by a full lattice repeat. Keep both image boundaries beyond
    // the largest window so the only difference is the work-unit cut.
    for (scale, shift) in [(1., 64), (1.5, 96), (2., 128)] {
        let full = fixture(CellRegion::new([0; 2], [832; 2]), 1., sample);
        let shifted = fixture(
            CellRegion::new([shift; 2], [832 - shift as u32; 2]),
            1.,
            sample,
        );
        let filtered = |v| apply(v, settings(scale, 0.7, 0.8)).unwrap();
        let wide = CellRegion::new([477, 476], [70, 72]);
        let cross = CellRegion::new([502, 498], [23, 26]);
        let pixels = read(&context, &queue, filtered(full), [17, 15], wide);
        let local = read(&context, &queue, filtered(shifted), [31, 29], cross);
        for (i, p) in local.into_iter().enumerate() {
            let at = [
                cross.x + (i % cross.width as usize) as i32,
                cross.y + (i / cross.width as usize) as i32,
            ];
            assert_eq!(p, pixels[wide.index(at)], "scale {scale} at {at:?}");
        }
    }
}

#[test]
fn coherent_chroma_repeats_survive_while_fine_colour_noise_fades() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([0; 2], [320, 96]);
    // A broad wave and independent broadband noise distinguish rejection from
    // removing an unrelated, coherent tone at Nyquist.
    fn broad(x: i32, _: i32) -> f32 {
        (TAU * x as f32 / 48.).cos()
    }
    let source = fixture(bounds, 1., |x, y| {
        let tint = 0.006 * broad(x, y) + 0.008 * noise(x, y);
        (Vec3::splat(0.22) + HUE * tint).extend(0.4).to_array()
    });
    let region = CellRegion::new([112, 42], [96, 12]);
    let render = |v| read(&context, &queue, v, [49, 7], region);
    let original = render(source.clone());
    let at = |scale| render(apply(source.clone(), settings(scale, 0., 1.)).unwrap());
    let small = at(0.25);
    let large = at(2.);
    let amplitude = |pixels: &[[f32; 4]], wave: fn(i32, i32) -> f32| {
        pixels
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let x = region.x + i as i32 % region.width as i32;
                let y = region.y + i as i32 / region.width as i32;
                HUE.dot(rgb(*p) - Vec3::splat(0.22)) * wave(x, y)
            })
            .sum::<f32>()
            .abs()
            / pixels.len() as f32
    };
    let baseline = amplitude(&original, broad);
    assert!(baseline > 1e-3);
    assert!(amplitude(&small, broad) > 0.85 * baseline);
    assert!(amplitude(&large, broad) > 0.85 * baseline);
    let fine = amplitude(&original, noise);
    assert!(fine > 1e-3);
    assert!(amplitude(&small, noise) < 0.4 * fine);
    assert!(amplitude(&large, noise) < 0.4 * fine);
    for (a, b) in at(1.25 - 1e-5).into_iter().zip(at(1.25 + 1e-5)) {
        assert!((rgb(a) - rgb(b)).abs().max_element() < 2e-6);
    }
}

#[test]
fn increasing_scale_fades_broader_chroma_clumps_without_restoring_fine_noise() {
    // Smooth a coarse random lattice, not a single sinusoid: a repeat has
    // concentrated spectral peaks even when the period matches these clumps.
    fn clump(x: i32, y: i32) -> f32 {
        let sample = |u: i32, v: i32| noise(u + 1000, v);
        let ramp = |v: i32| {
            let t = v.rem_euclid(16) as f32 / 16.;
            t * t * (3. - 2. * t)
        };
        let u = x.div_euclid(16);
        let v = y.div_euclid(16);
        let row = |j| sample(u, j) * (1. - ramp(x)) + sample(u + 1, j) * ramp(x);
        row(v) * (1. - ramp(y)) + row(v + 1) * ramp(y)
    }

    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let source = fixture(CellRegion::new([0; 2], [512; 2]), 1., |x, y| {
        let tint = 0.004 * clump(x, y) + 0.008 * noise(x, y);
        (Vec3::splat(0.22) + HUE * tint).extend(1.).to_array()
    });
    let region = CellRegion::new([128; 2], [256; 2]);
    let render = |scale| {
        let input = apply(source.clone(), settings(scale, 0., 1.)).unwrap();
        read(&context, &queue, input, [128; 2], region)
    };
    let original = read(&context, &queue, source.clone(), [128; 2], region);
    let small = render(0.25);
    let large = render(2.);
    let projection = |pixels: &[[f32; 4]], component: fn(i32, i32) -> f32| {
        pixels
            .iter()
            .enumerate()
            .map(|(i, pixel)| {
                let x = region.x + i as i32 % region.width as i32;
                let y = region.y + i as i32 / region.width as i32;
                HUE.dot(rgb(*pixel) - Vec3::splat(0.22)) * component(x, y)
            })
            .sum::<f32>()
            .abs()
    };
    let broad = projection(&original, clump);
    let fine = projection(&original, noise);
    assert!(broad > 1. && fine > 1.);
    assert!(projection(&small, clump) > 0.85 * broad);
    assert!(projection(&large, clump) < 0.6 * broad);
    for result in [small, large] {
        assert!(projection(&result, noise) < 0.4 * fine);
    }
}

#[test]
fn isolated_chroma_specks_do_not_spread_into_a_flat_surround() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([0; 2], [64, 32]);
    let source = fixture(bounds, 1., |x, y| {
        let amplitude = match [x, y] {
            [16, 16] => 0.012,
            [48, 16] => 0.065,
            _ => 0.,
        };
        (Vec3::splat(0.2) + HUE.normalize() * amplitude)
            .extend(1.)
            .to_array()
    });
    let root = apply(source, settings(0.5, 0., 1.)).unwrap();
    let pixels = read(&context, &queue, root, [23, 19], bounds);
    for (i, p) in pixels.into_iter().enumerate() {
        let remaining = (rgb(p) - Vec3::splat(0.2)).abs().max_element();
        let at = [i % bounds.width as usize, i / bounds.width as usize];
        let limit = match at {
            [16, 16] => 0.0012,
            [48, 16] => 0.0065,
            _ => 2e-4,
        };
        assert!(remaining < limit, "colour residual at {at:?}: {remaining}");
    }
}

#[test]
fn signed_and_hdr_fields_stay_stable_across_scale_transitions() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([-3, -7], [83, 77]);
    let output = |pitch| {
        let source = fixture(bounds, pitch, |x, y| {
            let value = if x < 42 { -0.035 } else { 2.7 };
            let d = alternating(x + y) * 0.004;
            [value + d, value - d, value, 0.44]
        });
        read(
            &context,
            &queue,
            apply(source, settings(2., 0.8, 0.9)).unwrap(),
            [37, 26],
            bounds,
        )
    };
    // Cross each junction between neighbouring interpolations.
    for boundary in [4., 6., 8., 12., 16., 24., 32., 48., 64., 96.] {
        let a = output(128. / (boundary - 1e-5));
        let b = output(128. / (boundary + 1e-5));
        for (p, q) in a.into_iter().zip(b) {
            assert!((rgb(p) - rgb(q)).abs().max_element() < 1e-5);
            assert_eq!(p[3], 0.44);
        }
    }
}
