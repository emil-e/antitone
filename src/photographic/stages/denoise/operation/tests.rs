use super::*;
use crate::evaluation::{self, Grid, Region, Source};
use glam::Vec3;

const Y: Vec3 = Vec3::new(0.27222872, 0.67408177, 0.05368951);

struct Pixels {
    region: CellRegion,
    values: Vec<[f32; 4]>,
}

impl Source for Pixels {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(self.region),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let bounds = self.domain().finite()?;
        assert!(bounds.contains_region(region));
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| self.values[bounds.index([x, y])])
            })
            .collect())
    }
}

#[test]
fn denoise_preserves_orthogonal_detail_and_tiles() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let chroma = Vec3::new(Y.y, -Y.x, 0.);
    let datum = |x: usize, y: usize| {
        let base = if x < 35 { 0.18 } else { 0.09 };
        let light = if (x + y).is_multiple_of(2) {
            0.002
        } else {
            -0.002
        };
        let color = if x.is_multiple_of(2) { 0.004 } else { -0.004 };
        let stripe = if (48..51).contains(&x) { 0.2 } else { 0. };
        (Vec3::splat(base + light) + chroma * (color + stripe))
            .extend(0.)
            .to_array()
    };
    let data: Vec<_> = (0..64 * 48).map(|i| datum(i % 64, i / 64)).collect();
    let region = CellRegion::new([7, 5], [64, 48]);
    let input = evaluation::source(Arc::new(Pixels {
        region,
        values: data.clone(),
    }));
    assert!(input.same_definition(&apply(input.clone(), Default::default()).unwrap()));
    let unused_scale = DenoiseSettings {
        scale: 0.,
        ..Default::default()
    };
    assert!(input.same_definition(&apply(input.clone(), unused_scale).unwrap()));
    assert!(
        apply(
            input.clone(),
            DenoiseSettings {
                luminance: 0.5,
                ..unused_scale
            }
        )
        .is_err()
    );
    let read = |root, tile| read(&context, &queue, root, tile, region);
    let with = |luminance, chroma| {
        apply(
            input.clone(),
            DenoiseSettings {
                scale: 1.,
                luminance,
                chroma,
            },
        )
        .unwrap()
    };
    let color_only = read(with(0., 1.), [64, 48]);
    let tiled = read(with(0., 1.), [21, 17]);
    let luma_only = read(with(1., 0.), [64, 48]);
    let both = read(with(1., 1.), [64, 48]);
    let rgb = |p: [f32; 4]| Vec3::new(p[0], p[1], p[2]);
    let chroma_delta = |p| {
        let p = rgb(p);
        p.x - p.y
    };
    for i in 0..data.len() {
        let original = rgb(data[i]);
        let a = rgb(color_only[i]);
        let b = rgb(luma_only[i]);
        assert!(
            (a - rgb(tiled[i])).abs().max_element() < 2e-7,
            "tile seam at {i}"
        );
        assert!((Y.dot(a) - Y.dot(original)).abs() < 2e-7);
        assert!((b.x - b.y - (original.x - original.y)).abs() < 2e-7);
        assert!((Y.dot(rgb(both[i])) - Y.dot(b)).abs() < 2e-7);
        assert!((chroma_delta(both[i]) - chroma_delta(color_only[i])).abs() < 2e-7);
    }
    let flat = 24 * 64 + 24;
    let contrast =
        |samples: &[[f32; 4]]| chroma_delta(samples[flat]) - chroma_delta(samples[flat + 1]);
    assert!(contrast(&color_only).abs() < 0.2 * contrast(&data).abs());
    let luma = |samples: &[[f32; 4]]| Y.dot(rgb(samples[flat]) - rgb(samples[flat + 1]));
    assert!(luma(&luma_only).abs() < 0.2 * luma(&data).abs());
    let edge = 24 * 64 + 48;
    assert!(chroma_delta(color_only[edge]) > 0.9 * chroma_delta(data[edge]));

    for boundary in [2_f64.sqrt(), 8_f64.sqrt()] {
        let near = |scale| {
            read(
                apply(
                    input.clone(),
                    DenoiseSettings {
                        scale,
                        luminance: 0.7,
                        chroma: 1.,
                    },
                )
                .unwrap(),
                [64, 48],
            )
        };
        let left = near(boundary - 1e-5);
        let right = near(boundary + 1e-5);
        for (a, b) in left.into_iter().zip(right) {
            assert!((rgb(a) - rgb(b)).abs().max_element() < 2e-6);
        }
    }
}

#[test]
fn fine_chroma_does_not_exempt_stronger_isolated_specks() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let region = CellRegion::new([0; 2], [64, 32]);
    let color = Vec3::new(Y.y, -Y.x, 0.).normalize();
    let weak = [16, 16];
    let strong = [48, 16];
    let values = (0..region.bottom())
        .flat_map(|y| {
            (0..region.right()).map(move |x| {
                let noise = match [x, y] {
                    p if p == weak => 0.012,
                    p if p == strong => 0.065,
                    _ => 0.,
                };
                (Vec3::splat(0.2) + noise * color).extend(0.).to_array()
            })
        })
        .collect();
    let source = evaluation::source(Arc::new(Pixels { region, values }));
    for chroma in [0.65, 1.] {
        let denoised = apply(
            source.clone(),
            DenoiseSettings {
                scale: 1.,
                chroma,
                luminance: 0.,
            },
        )
        .unwrap();
        let pixels = read(&context, &queue, denoised, [23, 19], region);
        let response = |at, input| {
            let p = Vec3::from_array(pixels[region.index(at)][..3].try_into().unwrap());
            color.dot(p - Vec3::splat(0.2)) / input
        };
        let weak_retained = response(weak, 0.012);
        let strong_retained = response(strong, 0.065);
        assert!(strong_retained < 0.65);
        assert!(
            (weak_retained - strong_retained).abs() < 0.015,
            "isolated specks diverged at Chroma {chroma}: {weak_retained} vs {strong_retained}"
        );
    }
}

fn read(
    context: &evaluation::Context,
    queue: &crate::gpu::submission::Queue,
    root: Value,
    tile: [u32; 2],
    region: CellRegion,
) -> Vec<[f32; 4]> {
    let region_of_interest = region;
    let domain = root.domain();
    let request = context
        .request(
            root,
            Region {
                bounds: region,
                grid: domain.grid,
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
            |region, block| {
                let bounds = region_of_interest;
                for (row, values) in block.chunks_exact(region.width as usize).enumerate() {
                    let offset = bounds.index([region.x, region.y + row as i32]);
                    pixels[offset..offset + values.len()].copy_from_slice(values);
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    pixels
}

#[test]
fn large_denoise_requests_use_bounded_units_with_one_input_halo_each() {
    let bounds = CellRegion::new([12, 12], [8640, 5760]);
    let source = evaluation::source(Arc::new(Pixels {
        region: bounds,
        values: Vec::new(),
    }));
    let settings = DenoiseSettings {
        scale: 32.,
        luminance: 0.3,
        chroma: 1.,
    };
    let denoised = apply(source.clone(), settings).unwrap();
    let luminance_only = apply(
        source,
        DenoiseSettings {
            scale: 32.,
            luminance: 0.3,
            chroma: 0.,
        },
    )
    .unwrap();
    let view = CellRegion::new([123, 234], [3073, 1137]);
    let denoised = denoised.operation_as::<Denoise>().unwrap();
    let luminance_only = luminance_only.operation_as::<Denoise>().unwrap();
    let units = denoised
        .work_units(view, Tiling { tile: [4096; 2] })
        .unwrap();
    let mut covered = 0;
    for unit in units {
        assert!(bounds.contains_region(unit));
        assert_eq!((unit.x - bounds.x) % 256, 0);
        assert_eq!((unit.y - bounds.y) % 256, 0);
        assert_eq!([unit.width, unit.height], [256; 2]);
        let width = unit.right().min(view.right()) - unit.x.max(view.x);
        let height = unit.bottom().min(view.bottom()) - unit.y.max(view.y);
        assert!(width > 0 && height > 0);
        assert_eq!(
            denoised.reads(unit).unwrap(),
            [Read::new(0, unit.expanded([127; 2], Some(bounds)).unwrap())]
        );
        assert_eq!(
            luminance_only.reads(unit).unwrap(),
            [Read::new(0, unit.expanded([126; 2], Some(bounds)).unwrap())]
        );
        covered += (width * height) as u32;
    }
    assert_eq!(covered, view.width * view.height);
}

#[test]
fn denoise_windows_crossing_both_unit_boundaries_match_a_single_window() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let image = |region: CellRegion| {
        let values = (region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| {
                    let luma = 0.22 + 0.006 * (x as f32 / 11. + y as f32 / 23.).sin();
                    let color = 0.004 * (x as f32 / 7. - y as f32 / 9.).cos();
                    [luma + color, luma, luma - color, 0.]
                })
            })
            .collect();
        evaluation::source(Arc::new(Pixels { region, values }))
    };
    let input = image(CellRegion::new([0; 2], [512; 2]));
    // Moving the unit origin puts the test window inside one unit without changing
    // any contributing original samples, even for the largest halo.
    let shifted = image(CellRegion::new([64; 2], [448; 2]));
    let multi_unit = CellRegion::new([31, 39], [311, 307]);
    let crossing = CellRegion::new([246, 242], [23, 26]);
    for scale in [26., 32.] {
        let denoised = |input: &Value| {
            apply(
                input.clone(),
                DenoiseSettings {
                    scale,
                    luminance: 0.3,
                    chroma: 1.,
                },
            )
            .unwrap()
        };
        let full = read(&context, &queue, denoised(&input), [512; 2], multi_unit);
        let local = read(&context, &queue, denoised(&shifted), [512; 2], crossing);
        for (i, local) in local.into_iter().enumerate() {
            let x = crossing.x + (i as i32 % crossing.width as i32);
            let y = crossing.y + (i as i32 / crossing.width as i32);
            let full = full[multi_unit.index([x, y])];
            assert_eq!(full, local, "({x}, {y})");
        }
    }
}

#[test]
fn film_colour_guide_removes_broad_mottle_but_keeps_a_colour_edge() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let region = CellRegion::new([0; 2], [512, 24]);
    let color = Vec3::new(Y.y, -Y.x, 0.).normalize();
    let wave = |x: i32| (std::f32::consts::TAU * x as f32 / 100.).cos();
    let datum = |x| {
        let edge = if x < 310 { 0. } else { 0.12 };
        let luma = 0.27 + if x % 2 == 0 { 0.006 } else { -0.006 };
        (Vec3::splat(luma) + (wave(x) * 0.008 + edge) * color)
            .extend(0.62)
            .to_array()
    };
    let values: Vec<_> = (0..region.height)
        .flat_map(|_| (0..region.right()).map(datum))
        .collect();
    let source = evaluation::source(Arc::new(Pixels { region, values }));
    let inner = CellRegion::new([64, 5], [350, 12]);
    let result = |scale| {
        let root = apply(
            source.clone(),
            DenoiseSettings {
                scale,
                luminance: 0.,
                chroma: 0.65,
            },
        )
        .unwrap();
        read(&context, &queue, root, [96, 12], inner)
    };
    let rgb = |p: [f32; 4]| Vec3::new(p[0], p[1], p[2]);
    let film = result(32.);
    let at = |x| film[inner.index([x, 8])];
    let mottling = |sample: &dyn Fn(i32) -> [f32; 4]| {
        (100..200)
            .map(|x| wave(x) * color.dot(rgb(sample(x))))
            .sum::<f32>()
    };
    assert!(mottling(&at) < 0.6 * mottling(&datum));
    let contrast =
        |sample: &dyn Fn(i32) -> [f32; 4]| color.dot(rgb(sample(314)) - rgb(sample(305)));
    assert!(contrast(&at) > 0.95 * contrast(&datum));
    for (i, pixel) in film.into_iter().enumerate() {
        let x = inner.x + i as i32 % inner.width as i32;
        assert!((Y.dot(rgb(pixel) - rgb(datum(x)))).abs() < 2e-7);
        assert_eq!(pixel[3], datum(x)[3]);
    }
    for octave in [2., 4., 8., 16.] {
        for (a, b) in result(octave - 1e-5).into_iter().zip(result(octave + 1e-5)) {
            assert!((rgb(a) - rgb(b)).abs().max_element() < 2e-6);
        }
    }
}

#[test]
fn denoise_coarse_scale_reduces_broad_mottling_and_fine_speckle() {
    let (device, queue) = crate::gpu::test_device();
    let context = evaluation::Context::new(&device, Default::default());
    let region = CellRegion::new([0, 0], [384, 32]);
    let color = Vec3::new(Y.y, -Y.x, 0.);
    let softness = |x: i32| (std::f32::consts::TAU * x as f32 / 128.).cos();
    let alternating = |x: i32| if x % 2 == 0 { 1. } else { -1. };
    let datum = |x| {
        (Vec3::splat(0.3) + (softness(x) * 0.014 + alternating(x) * 0.008) * color)
            .extend(0.)
            .to_array()
    };
    let source = evaluation::source(Arc::new(Pixels {
        region,
        values: (0..region.height)
            .flat_map(|_| (0..region.right()).map(datum))
            .collect(),
    }));
    let inner = CellRegion::new([128, 3], [128, 16]);
    let output = |scale, tile| {
        let root = apply(
            source.clone(),
            DenoiseSettings {
                scale,
                chroma: 1.,
                luminance: 0.,
            },
        )
        .unwrap();
        read(&context, &queue, root, tile, inner)
    };
    let original = read(&context, &queue, source.clone(), [128, 16], inner);
    let old_max = output(8., [128, 16]);
    let coarse = output(32., [128, 16]);
    let tiled = output(32., [23, 9]);
    let amplitude = |pixels: &[[f32; 4]], wave: &dyn Fn(i32) -> f32| {
        pixels
            .iter()
            .enumerate()
            .map(|(i, p)| (p[0] - p[1]) * wave(i as i32 % 128))
            .sum::<f32>()
            / pixels.len() as f32
    };
    let baseline = amplitude(&original, &softness);
    assert!(baseline > 0.006);
    // At this wavelength the 8 px kernel retains about 92%; the 32 px
    // setting should remove more than half while also targeting fine speckle.
    assert!(amplitude(&old_max, &softness) > 0.90 * baseline);
    assert!(amplitude(&coarse, &softness) < 0.5 * baseline);
    let fine = amplitude(&original, &alternating);
    assert!(amplitude(&old_max, &alternating) > 0.98 * fine);
    assert!(amplitude(&coarse, &alternating).abs() < 0.3 * fine);
    assert_eq!(coarse, tiled, "coarse support crosses both tile axes");
}
