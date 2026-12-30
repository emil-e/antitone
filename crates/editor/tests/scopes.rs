#[path = "support/calculation.rs"]
mod calculation;
#[path = "../../../tests/support/render_fixture.rs"]
mod render_fixture;
use antitone::{
    color::{Balance, film_wb_matrix, wb_matrix},
    crop::Crop,
    evaluation::{self, CellRegion, Context, Domain, Grid, Source, Value},
    frame_raster::FrameRaster,
    geometry::{Composition, FramePoint, Orientation, QuarterTurns, SourceRaster, SourceRegion},
    gpu::submission::Queue,
    gpu_scopes::trace,
    rendering::OutputTarget,
    scopes::{self, BINS, PLANE_LEN, Plot, Settings},
};
use glam::DVec3;
use std::sync::Arc;

#[path = "scopes/shared_renderer.rs"]
mod shared_renderer;

fn full_frame(size: [u32; 2]) -> FrameRaster {
    FrameRaster::full(
        Composition::new(
            SourceRegion {
                x: 0,
                y: 0,
                width: size[0],
                height: size[1],
            },
            Default::default(),
            Default::default(),
        )
        .unwrap(),
    )
    .unwrap()
}

async fn device() -> (wgpu::Device, antitone::gpu::submission::Queue) {
    let instance = antitone::gpu::instance();
    let adapter = instance.request_adapter(&Default::default()).await.unwrap();
    antitone::gpu::submission::request_device(&adapter, &Default::default())
        .await
        .unwrap()
}

// The fourth component carries coverage (bit 3), other sample metadata,
// or a negative invalid-sample marker, rather than presentation opacity.
struct TargetRaster {
    bounds: CellRegion,
    pixels: Vec<[f32; 4]>,
}

impl Source for TargetRaster {
    fn identity(&self) -> Option<evaluation::RetainedKey> {
        let bits = bytemuck::cast_slice::<_, u32>(&self.pixels);
        Some(evaluation::RetainedKey::new((
            "scope fixture",
            self.bounds,
            bits.to_vec(),
        )))
    }

    fn domain(&self) -> Domain {
        let mut grid = Grid::axis_aligned([0.; 2], [1.; 2]);
        grid.coverage = 8;
        Domain {
            bounds: Some(self.bounds),
            grid,
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, evaluation::Error> {
        let mut pixels = Vec::new();
        for y in region.y..region.bottom() {
            let start = self.bounds.index([region.x, y]);
            pixels.extend_from_slice(&self.pixels[start..start + region.width as usize]);
        }
        Ok(pixels)
    }
}

fn target_raster(size: [u32; 2], pixels: &[[f32; 4]]) -> Value {
    assert_eq!(pixels.len(), (size[0] * size[1]) as usize);
    evaluation::source(Arc::new(TargetRaster {
        bounds: CellRegion::new([0, 0], size),
        pixels: pixels.to_vec(),
    }))
}

struct Fixture {
    context: Context,
    queue: Queue,
}

impl Fixture {
    fn new() -> Self {
        let (device, queue) = pollster::block_on(device());
        Self {
            context: Context::new(&device, Default::default()),
            queue,
        }
    }

    fn evaluate(&self, image: Value, frame: FrameRaster, settings: Settings) -> Vec<[f32; 4]> {
        let mapping =
            frame
                .composition
                .texture_mapping(frame.min, frame.max, frame.composition.area());
        let value = trace(image, frame.output, mapping, settings.into()).unwrap();
        let trace = pollster::block_on(calculation::trace(&self.context, &self.queue, value));
        let pixels = calculation::trace_pixels(self.context.device(), &self.queue, &trace);
        assert_eq!(pixels.len(), PLANE_LEN);
        pixels
    }

    fn whole(&self, size: [u32; 2], pixels: &[[f32; 4]], settings: Settings) -> Vec<[f32; 4]> {
        self.evaluate(target_raster(size, pixels), full_frame(size), settings)
    }
}

fn check_trace(actual: &[[f32; 4]], frame: FrameRaster, samples: &[[f32; 4]], settings: Settings) {
    let (bins, columns, counts) = scopes::reference(frame.output, samples, settings).unwrap();
    let density = |n: u32, total: u32, scale: f64| {
        let share = f64::from(n) / f64::from(total.max(1));
        (0.18 * (1. + share * scale).log2()).min(1.)
    };
    for (i, pixel) in actual.iter().enumerate() {
        let expected = if settings.plot.is_vector() {
            let scale = 10000. * f64::from(settings.amplification).powi(2);
            let d = density(bins[i], counts.valid, scale);
            [
                (0.93 * d).max(0.025),
                (0.96 * d).max(0.025),
                d.max(0.025),
                1.,
            ]
        } else if settings.plot == Plot::Balance {
            [
                density(bins[i], counts.valid, 30000.),
                density(bins[PLANE_LEN + i], counts.valid, 30000.),
                0.,
                0.,
            ]
        } else {
            let total = columns[i % BINS as usize];
            std::array::from_fn(|c| density(bins[c * PLANE_LEN + i], total, 1000.))
        };
        // Compare every channel of every bin; only the f32 density transfer rounds.
        for (value, wanted) in pixel.iter().zip(expected) {
            assert!(
                (f64::from(*value) - wanted).abs() < 1e-6,
                "{settings:?} {frame:?} bin {i}: {pixel:?} vs {expected:?}"
            );
        }
    }
}

fn sdr_ramp(target: OutputTarget, size: [u32; 2]) -> Vec<[f32; 4]> {
    // Offset channel ramps put samples at encoded bin centres and keep the
    // geometry fixture's chroma projections away from bin boundaries.
    (0..size[0] * size[1])
        .map(|i| {
            let [r, g, b] = [0, 1, 2].map(|c| {
                let code = (i * (13 + c * 6) + 57 * c) % BINS;
                target
                    .decode((f64::from(code) + 0.5) / f64::from(BINS))
                    .unwrap() as f32
            });
            [r, g, b, 8.]
        })
        .collect()
}

#[test]
fn gpu_waveform_matches_scalar_rgb_and_luma_with_unusable_samples_omitted() {
    let gpu = Fixture::new();
    // At 64 rows a single hit is below saturation, so columns with one
    // unusable sample must brighten the remaining hits relative to full ones.
    let size = [17, 64];
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let mut pixels = sdr_ramp(target, size);
        pixels[..9].copy_from_slice(&[
            [0., 0., 0., 8.],
            [1., 1., 1., 8.],
            [f32::NAN, 0.1, 0.2, 8.],
            [f32::INFINITY, 0., 0., 8.],
            [-0.01, 0., 0., 8.],
            [1.01, 0., 0., 8.],
            [0., 0., 0., -1.],
            [0., 0., 0., 0.],
            [0., f32::NAN, 0., 8.],
        ]);
        let settings = Settings {
            target,
            ..Default::default()
        };
        let actual = gpu.whole(size, &pixels, settings);
        check_trace(&actual, full_frame(size), &pixels, settings);
    }
}

#[test]
fn unusable_samples_do_not_dim_or_add_to_the_trace() {
    let gpu = Fixture::new();
    let size = [1, 1024];
    // One coloured sample in 512 valid ones keeps both instruments below saturation.
    let mut pixels = vec![[0., 0., 0., 8.]; 1024];
    pixels[0] = [0.42, 0.26, 0.18, 8.];
    for plot in [Plot::Rgb, Plot::Vector] {
        let settings = Settings {
            plot,
            ..Default::default()
        };
        pixels[512..].fill([0.; 4]);
        let baseline = gpu.whole(size, &pixels, settings);
        check_trace(&baseline, full_frame(size), &pixels, settings);
        assert!(baseline.iter().any(|pixel| (0.1..0.9).contains(&pixel[0])));
        for excluded in [[0., 0., 0., -1.], [0.2, 0.3, 0.4, 7.], [1.01, 0., 0., 8.]] {
            pixels[512..].fill(excluded);
            let actual = gpu.whole(size, &pixels, settings);
            assert!(actual == baseline, "{plot:?} excluded {excluded:?}");
        }
    }
}

#[test]
fn hdr_waveform_bins_absolute_luminance_and_keeps_highlights_valid() {
    let gpu = Fixture::new();
    let pixels = [
        [2.52, 2.52, 2.52, 8.], // 252 nit neutral
        [10., 0., 0., 8.],      // 1000 nit red; Y = 262.7 nit in BT.2020
        [10.01, 0., 0., 8.],    // beyond the selected peak
    ];
    let size = [3, 1];
    let settings = Settings {
        target: OutputTarget::Rec2020_1000,
        plot: Plot::Luma,
        amplification: 1,
    };
    let actual = gpu.whole(size, &pixels, settings);
    check_trace(&actual, full_frame(size), &pixels, settings);
    assert_eq!(actual[191 * BINS as usize + 42][3], 1.);
    assert_eq!(actual[188 * BINS as usize + 128][3], 1.);
    assert_eq!(actual[128][0], 1., "peak red at the top");
    assert!(
        actual
            .as_chunks::<{ BINS as usize }>()
            .0
            .iter()
            .all(|row| row[213] == [0.; 4])
    );
}

#[test]
fn gpu_vector_projection_amplification_and_boundary_tolerance_match_scalar() {
    let gpu = Fixture::new();
    let side = BINS as usize;
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        for rgb in [
            [0., 0., 0.],
            [1., 1., 1.],
            [0.18, 0.18, 0.18],
            [0.2, 0.18, 0.18],
            [1., 0., 0.],
            [1., 0., 1.],
            [0., 0., 1.],
            [0., 1., 1.],
            [0., 1., 0.],
            [1., 1., 0.],
        ] {
            let pixels = [[rgb[0], rgb[1], rgb[2], 8.]];
            let image = target_raster([1, 1], &pixels);
            for amplification in [1, 2, 4, 8] {
                let settings = Settings {
                    target,
                    plot: Plot::Vector,
                    amplification,
                };
                let (expected, _, counts) = scopes::reference([1, 1], &pixels, settings).unwrap();
                let trace = gpu.evaluate(image.clone(), full_frame([1, 1]), settings);
                let mut hits = trace
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| **p != [0.025, 0.025, 0.025, 1.]);
                if counts.outside == 0 {
                    let (a, pixel) = hits.next().expect("missing on-plot colour");
                    assert_eq!(*pixel, [0.93, 0.96, 1., 1.]);
                    let b = expected.iter().position(|&count| count == 1).unwrap();
                    // Neutral and primary coordinates can fall exactly on a bin edge.
                    assert!(
                        (a % side).abs_diff(b % side) <= 1 && (a / side).abs_diff(b / side) <= 1,
                        "{settings:?} {rgb:?}: {a} / {b}"
                    );
                }
                assert!(
                    hits.next().is_none(),
                    "{settings:?} {rgb:?}: unexpected bin"
                );
            }
        }
    }
}

#[test]
fn scene_vector_translates_with_white_balance_and_ignores_exposure() {
    let gpu = Fixture::new();
    for (warmth, tint) in [(0., 0.), (0.03, -0.05), (-0.04, 0.02)] {
        let white = |strength: f64| {
            let balance = Balance {
                warmth: strength * warmth,
                tint: strength * tint,
            };
            wb_matrix(balance).unwrap() * DVec3::ONE
        };
        // Measure the neutral differential numerically. Its unit right/up
        // axes in AP1 point toward blue (away from yellow) and red vs green.
        let step = 1e-5;
        let delta = (white(step) - white(-step)) / (2. * step);
        let right = (2. * delta.z - delta.x - delta.y) / 6_f64.sqrt();
        let up = (delta.x - delta.y) / 2_f64.sqrt();
        // A faint density against off-plot samples makes even a dropped
        // extreme exposure observable, not just one in the wrong bin.
        let mut pixels = vec![[1., 0.1, 0.1, 8.]; 256 * 256];
        for (i, exposure) in [1e-24_f64, 0.18, 1., 1e24].into_iter().enumerate() {
            pixels[i] = (white(1.) * exposure).as_vec3().extend(8.).to_array();
        }
        let image = target_raster([256; 2], &pixels);
        for amplification in [1, 2, 4, 8] {
            let settings = Settings {
                plot: Plot::SceneVector,
                amplification,
                ..Default::default()
            };
            let actual = gpu.evaluate(image.clone(), full_frame([256; 2]), settings);
            let bin = |v: f64| ((1. + v * f64::from(amplification)) * 128.).floor() as usize;
            let expected = bin(-up) * BINS as usize + bin(right);
            let hits: Vec<_> = actual
                .iter()
                .enumerate()
                .filter_map(|(i, p)| (p[2] > 0.025).then_some(i))
                .collect();
            assert_eq!(hits, [expected], "{warmth}, {tint} at {amplification}×");
            let density =
                4. / pixels.len() as f32 * 10000. * (amplification * amplification) as f32;
            let intensity = (1. + density).log2() * 0.18;
            assert!((actual[expected][2] - intensity).abs() < 1e-6);
        }
    }
}

#[test]
fn scene_density_counts_signed_off_plot_light_but_omits_invalid_cones_and_uncovered_pixels() {
    let gpu = Fixture::new();
    let settings = Settings {
        plot: Plot::SceneVector,
        ..Default::default()
    };
    let size = [1, 1024];
    // All three cones are positive for this signed AP1 colour, outside the
    // plot. The brighter-than-white patch has one unsaturated hit.
    let mut pixels = vec![[-0.01, 1., 1., 8.]; 1024];
    pixels[0] = [4.2, 2.6, 1.8, 8.];
    let invalid = [
        [0., 0., 0., 8.],
        [1., 0., 0., 8.],
        [0., 1., 0., 8.],
        [0., 0., 1., 8.],
        [f32::NAN, 1., 1., 8.],
        [1., f32::INFINITY, 1., 8.],
        [f32::MAX / 2., f32::MAX / 2., f32::MAX, 8.],
        [1., 1., 1., 7.],
        [1., 1., 1., -1.],
    ];
    for (i, pixel) in pixels[512..].iter_mut().enumerate() {
        *pixel = invalid[i % invalid.len()];
    }
    let trace = gpu.whole(size, &pixels, settings);
    // The scalar reference takes coverage, not the attachment's metadata bits.
    for pixel in &mut pixels {
        if pixel[3] == 7. {
            pixel[3] = 0.;
        }
    }
    check_trace(&trace, full_frame(size), &pixels, settings);
    let mut hits = trace.iter().filter(|p| p[2] > 0.025);
    let expected = (1_f32 + 10000. / 512.).log2() * 0.18;
    let hit = hits.next().expect("missing bright scene patch");
    assert!((hit[2] - expected).abs() < 1e-6, "{hit:?}");
    assert!(hits.next().is_none());
}

#[test]
fn balance_translates_exposure_and_the_two_wb_axes_independently() {
    let gpu = Fixture::new();
    let settings = Settings {
        plot: Plot::Balance,
        ..Default::default()
    };
    // Place the cast at bin centres. Bradford WB adds its coordinates
    // without changing the product of the cone responses.
    let wb = |warmth, tint| wb_matrix(Balance { warmth, tint }).unwrap();
    let grey = DVec3::splat(0.18 * 2_f64.powf(1. / 64.));
    let cast = wb(24.5 / 128., -29.5 * 0.3 / 128.) * grey;
    let adjusted = wb(0.25, 0.15) * cast;
    let pixels =
        [grey / 4., cast, adjusted, cast * 8.].map(|rgb| rgb.as_vec3().extend(8.).to_array());
    let trace = gpu.whole([4, 1], &pixels, settings);
    // Warmth moves 32 rows up; Tint moves 64. Three stops move both
    // measurements 96 columns to the right, with no change in their rows.
    let at = |x: usize, y: usize| trace[y * BINS as usize + x];
    assert_eq!(at(64, 128), [1., 1., 0., 0.]);
    for (x, warm, tint) in [(128, 103, 157), (128, 71, 93), (224, 103, 157)] {
        assert_eq!(at(x, warm), [1., 0., 0., 0.]);
        assert_eq!(at(x, tint), [0., 1., 0., 0.]);
    }
    assert_eq!(trace.iter().flatten().filter(|&&v| v != 0.).count(), 8);
    check_trace(&trace, full_frame([4, 1]), &pixels, settings);
}

#[test]
fn balance_clips_each_axis_but_normalizes_both_by_all_usable_samples() {
    let gpu = Fixture::new();
    let settings = Settings {
        plot: Plot::Balance,
        ..Default::default()
    };
    let size = [8, 1024];
    // Exactly 4096 usable samples. Most lie just beyond either EV edge
    // or beyond both WB ranges (signed AP1 with positive cone responses).
    let mut pixels = vec![[0.; 4]; 8192];
    pixels[..1024].fill([0.011, 0.011, 0.011, 8.]);
    pixels[1024..2048].fill([2.9, 2.9, 2.9, 8.]);
    pixels[2048..4096].fill([-0.3, 1., 1., 8.]);
    let invalid = [
        [0., 0., 0., 8.],
        [1., 0., 0., 8.],
        [f32::NAN, 1., 1., 8.],
        [1., f32::INFINITY, 1., 8.],
        [1., 1., 1., 0.],
        [1., 1., 1., -1.],
    ];
    for (i, pixel) in pixels[4096..].iter_mut().enumerate() {
        *pixel = invalid[i % invalid.len()];
    }

    let sample = |warmth, tint| {
        let grey = DVec3::splat(0.18 * 2_f64.powf(1. / 64.));
        let rgb = film_wb_matrix(Balance { warmth, tint }) * grey;
        rgb.as_vec3().extend(8.).to_array()
    };
    pixels[0] = sample(0.19, 0.31);
    pixels[1] = sample(-1.01, -0.07);
    pixels[2] = sample(1.01, -0.07);
    let trace = gpu.whole(size, &pixels, settings);
    let expected = |hits: f32| (1. + hits / 4096. * 30000.).log2() * 0.18;
    let at = |row: usize| trace[row * BINS as usize + 128];
    assert!((at(103)[0] - expected(1.)).abs() < 1e-6);
    assert!((at(157)[1] - expected(2.)).abs() < 1e-6);
    assert_eq!(trace.iter().flatten().filter(|&&v| v != 0.).count(), 2);
    check_trace(&trace, full_frame(size), &pixels, settings);
}

#[test]
fn vector_intensity_tracks_chroma_density_not_zoomed_bin_occupancy() {
    let gpu = Fixture::new();
    let size = [512, 512];
    let valid = size[0] * size[1];
    let expected = (1. + 64. / f64::from(valid) * 10000.).log2() * 0.18;
    for (plot, target) in [
        (Plot::Vector, OutputTarget::Srgb),
        (Plot::Vector, OutputTarget::DisplayP3),
        (Plot::SceneVector, OutputTarget::Srgb),
    ] {
        for amplification in [1_u32, 2, 4, 8] {
            // Equal density occupies gain² more bins. Off-plot red still
            // counts in the denominator; pure AP1 red has a negative cone.
            let red = if plot == Plot::SceneVector {
                [1., 0.1, 0.1, 8.]
            } else {
                [1., 0., 0., 8.]
            };
            let mut pixels = vec![red; valid as usize];
            pixels[..64 / amplification.pow(2) as usize].fill([0.2, 0.18, 0.18, 8.]);
            let settings = Settings {
                target,
                plot,
                amplification,
            };
            let actual = gpu.whole(size, &pixels, settings);
            let mut faint = actual.iter().filter(|p| p[2] > 0.025 && p[2] < 1.);
            let pixel = faint.next().expect("missing unsaturated density");
            assert!(faint.next().is_none());
            for (c, tint) in [0.93, 0.96, 1.].into_iter().enumerate() {
                assert!(
                    (f64::from(pixel[c]) - expected * tint).abs() < 1e-6,
                    "{settings:?}: {pixel:?}"
                );
            }
            assert!(pixel[2] > 0.3, "default intensity must remain useful");
        }
    }
}

#[test]
fn sdr_waveform_places_middle_grey_at_its_encoded_level() {
    let gpu = Fixture::new();
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let settings = Settings {
            target,
            ..Default::default()
        };
        let trace = gpu.whole([1, 1], &[[0.18, 0.18, 0.18, 8.]], settings);
        // 18% linear is about 46.14% encoded, both in RGB and in luma.
        assert_eq!(trace[137 * BINS as usize + 128], [1.; 4]);
        assert_eq!(trace[209 * BINS as usize + 128], [0.; 4]);
    }
}

#[test]
fn composed_scope_traces_follow_frame_centres_not_the_source_bounding_rectangle() {
    let gpu = Fixture::new();
    let size = [17, 11];
    let area = SourceRegion {
        x: 12,
        y: 34,
        width: size[0],
        height: size[1],
    };
    let source = SourceRaster::new(area, size).unwrap();
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let mut pixels = sdr_ramp(target, size);
        pixels[0] = [f32::NAN, 0., 0., 8.];
        let image = target_raster(size, &pixels);
        let crop = Crop::from_region(SourceRegion {
            x: 15,
            y: 37,
            width: 11,
            height: 5,
        });
        for turns in [
            QuarterTurns::Zero,
            QuarterTurns::One,
            QuarterTurns::Two,
            QuarterTurns::Three,
        ] {
            for reflected in [false, true] {
                for crop in [
                    None,
                    Some(crop),
                    Some(
                        Crop {
                            angle: 13_f64.to_radians(),
                            ..crop
                        }
                        .constrained(area)
                        .unwrap(),
                    ),
                ] {
                    let composition = Composition::with_crop(
                        area,
                        Orientation {
                            turns,
                            flip_horizontal: reflected,
                            ..Default::default()
                        },
                        Orientation {
                            turns: QuarterTurns::One,
                            flip_vertical: reflected,
                            ..Default::default()
                        },
                        crop,
                    )
                    .unwrap();
                    let extent = composition.size();
                    let output = if composition.is_exact() {
                        extent
                    } else {
                        [7, 5]
                    };
                    let frame = FrameRaster::new(
                        composition,
                        FramePoint([0., 0.]),
                        FramePoint(extent.map(f64::from)),
                        output,
                    )
                    .unwrap();
                    let mapped: Vec<_> = (0..output[0] * output[1])
                        .map(|i| {
                            let point = frame.source_point([
                                f64::from(i % output[0]) + 0.5,
                                f64::from(i / output[0]) + 0.5,
                            ]);
                            let xy = source.raster_point(point).0.map(|v| v.floor() as u32);
                            assert!(xy[0] < size[0] && xy[1] < size[1]);
                            pixels[(xy[1] * size[0] + xy[0]) as usize]
                        })
                        .collect();
                    for plot in [Plot::Rgb, Plot::Vector] {
                        let settings = Settings {
                            target,
                            plot,
                            amplification: 1,
                        };
                        let actual = gpu.evaluate(image.clone(), frame, settings);
                        check_trace(&actual, frame, &mapped, settings);
                    }
                }
            }
        }
    }
}
