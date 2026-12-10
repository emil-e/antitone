use super::*;
use crate::evaluation::{self, Grid, Region, Source};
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

fn settings(grain_size: f64, luminance: f64, chroma: f64) -> FilmNoiseReduction {
    FilmNoiseReduction {
        grain_size,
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
fn denoise_estimates_are_independent_and_amounts_blend_in_linear_light() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([7, 5], [96, 72]);
    let input = fixture(bounds, 1., |x, y| {
        let light = 0.18 + 0.002 * alternating(x + y);
        let tint = 0.003 * alternating(x) + if x >= 70 { 0.15 } else { 0. };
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
    let with = |l, c| apply(input.clone(), settings(2.4, l, c)).unwrap();
    let a = with(1., 0.);
    let b = with(0., 1.);
    let both = with(0.35, 0.65);
    assert_eq!(a.inputs().len(), 2);
    assert_eq!(b.inputs().len(), 2);
    assert_eq!(both.inputs().len(), 3);
    for (single, common) in [(&a, &both.inputs()[1]), (&b, &both.inputs()[2])] {
        assert!(single.inputs()[1].same_definition(common));
        assert!(common.inputs()[0].same_definition(&input));
    }
    let render = |v| read(&context, &queue, v, [41, 31], bounds);
    let original = render(input.clone());
    let luma = render(a);
    let chroma = render(b);
    let blended = render(both);
    assert_eq!(render(with(f64::MAX, -0.5)), luma);
    assert_eq!(render(with(-0.5, f64::MAX)), chroma);
    assert_eq!(render(with(f64::NAN, 1.)), chroma);
    for i in 0..original.len() {
        let orig = rgb(original[i]);
        let l = rgb(luma[i]) - orig;
        let c = rgb(chroma[i]) - orig;
        assert!((l.x - l.y).abs() < 5e-8 && (l.x - l.z).abs() < 5e-8);
        assert!(Y.dot(c).abs() < 5e-8);
        let expected = orig + 0.35 * l + 0.65 * c;
        assert!((expected - rgb(blended[i])).abs().max_element() < 1e-7);
        assert_eq!(original[i][3], blended[i][3]);
    }
    let contrast = |samples: &[[f32; 4]], at: [i32; 2], delta: [i32; 2], axis: Vec3| {
        axis.dot(
            rgb(samples[bounds.index(at)])
                - rgb(samples[bounds.index([at[0] + delta[0], at[1] + delta[1]])]),
        )
        .abs()
    };
    assert!(contrast(&luma, [32, 24], [1, 0], Y) < 0.4 * contrast(&original, [32, 24], [1, 0], Y));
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
fn denoise_composed_shader_variants_validate_without_a_device() {
    let region = CellRegion::new([2, 3], [24, 19]);
    for pitch in [1., 128. / 52.] {
        let source = fixture(region, pitch, |_, _| {
            unreachable!("shader validation must not read pixels")
        });
        let result = apply(source, settings(4., 0.6, 0.8)).unwrap();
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
    let combined = apply(source, settings(8., 0.3, 1.)).unwrap();
    let view = CellRegion::new([123, 234], [3073, 1137]);
    let operation = combined.operation_as::<Finish>().unwrap();
    let tiling = Tiling { tile: [4096; 2] };
    let units = operation.work_units(view, tiling).unwrap();
    let endpoints = [&combined.inputs()[1], &combined.inputs()[2]]
        .map(|one| one.operation_as::<directional::Endpoint>().unwrap());
    let mut covered = 0;
    for unit in units {
        assert!(bounds.contains_region(unit));
        assert_eq!((unit.x - bounds.x) % 256, 0);
        assert_eq!((unit.y - bounds.y) % 256, 0);
        assert_eq!([unit.width, unit.height], [256; 2]);
        for endpoint in endpoints {
            assert_eq!(
                endpoint
                    .work_units(unit, tiling)
                    .unwrap()
                    .collect::<Vec<_>>(),
                [unit]
            );
            assert_eq!(
                endpoint.reads(unit).unwrap(),
                [Read::new(0, unit.expanded([127; 2], Some(bounds)).unwrap())]
            );
        }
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
    let full = fixture(CellRegion::new([0; 2], [385; 2]), 1., sample);
    // Shift by a whole hop: the neighbourhood is unchanged but the test
    // window now sits inside one unit rather than across four units.
    let shifted = fixture(CellRegion::new([64; 2], [321; 2]), 1., sample);
    let filtered = |v| apply(v, settings(4., 0.7, 0.8)).unwrap();
    let wide = CellRegion::new([221, 220], [70, 72]);
    let cross = CellRegion::new([246, 242], [23, 26]);
    let pixels = read(&context, &queue, filtered(full), [17, 15], wide);
    let local = read(&context, &queue, filtered(shifted), [31, 29], cross);
    for (i, p) in local.into_iter().enumerate() {
        let at = [
            cross.x + (i % cross.width as usize) as i32,
            cross.y + (i / cross.width as usize) as i32,
        ];
        assert_eq!(p, pixels[wide.index(at)], "at {at:?}");
    }
}

#[test]
fn size_reaches_broader_chroma_without_bringing_back_fine_colour_noise() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let bounds = CellRegion::new([0; 2], [320, 96]);
    // A broad wave and independent broadband noise distinguish rejection from
    // removing an unrelated, coherent tone at Nyquist.
    fn broad(x: i32, _: i32) -> f32 {
        (TAU * x as f32 / 48.).cos()
    }
    fn noise(x: i32, y: i32) -> f32 {
        let mut hash = (x as u32).wrapping_add((y as u32).wrapping_mul(0x9e37_79b9));
        hash = (hash ^ (hash >> 16)).wrapping_mul(0x7feb_352d);
        hash = (hash ^ (hash >> 15)).wrapping_mul(0x846c_a68b);
        hash ^= hash >> 16;
        (hash >> 8) as f32 / 8_388_608. - 1.
    }
    let source = fixture(bounds, 1., |x, y| {
        let tint = 0.006 * broad(x, y) + 0.008 * noise(x, y);
        (Vec3::splat(0.22) + HUE * tint).extend(0.4).to_array()
    });
    let region = CellRegion::new([112, 42], [96, 12]);
    let render = |v| read(&context, &queue, v, [49, 7], region);
    let original = render(source.clone());
    let at = |size| render(apply(source.clone(), settings(size, 0., 1.)).unwrap());
    let small = at(0.5);
    let large = at(4.);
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
    assert!(amplitude(&large, broad) < 0.6 * baseline);
    let fine = amplitude(&original, noise);
    assert!(fine > 1e-3);
    assert!(amplitude(&small, noise) < 0.4 * fine);
    assert!(amplitude(&large, noise) < 0.4 * fine);
    for (a, b) in at(2.5 - 1e-5).into_iter().zip(at(2.5 + 1e-5)) {
        assert!((rgb(a) - rgb(b)).abs().max_element() < 2e-6);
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
    let root = apply(source, settings(1., 0., 1.)).unwrap();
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
fn signed_and_hdr_fields_stay_stable_across_mixed_radix_aperture_transitions() {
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
            apply(source, settings(4., 0.8, 0.9)).unwrap(),
            [37, 26],
            bounds,
        )
    };
    // 48 to 56 cells, with a two-cell blend surrounding the midpoint.
    for boundary in [51., 53.] {
        let a = output(128. / (boundary - 1e-5));
        let b = output(128. / (boundary + 1e-5));
        for (p, q) in a.into_iter().zip(b) {
            assert!((rgb(p) - rgb(q)).abs().max_element() < 1e-5);
            assert_eq!(p[3], 0.44);
        }
    }
}
