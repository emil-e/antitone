use super::*;
use crate::{
    evaluation::{self, Context, Region, Source},
    gpu::submission::Queue,
};

fn evaluate(
    device: &wgpu::Device,
    queue: &Queue,
    context: &Context,
    trace: Value,
) -> Vec<[f32; 4]> {
    let grid = trace.domain().grid;
    let bounds = trace.domain().finite().unwrap();
    let request = context
        .request(trace, Region { bounds, grid }, Tiling { tile: [128; 2] })
        .unwrap();
    let image = pollster::block_on(context.request_images(queue, vec![request]))
        .unwrap()
        .pop()
        .unwrap();
    let pixels = crate::evaluation_gpu::read_rgba32f(device, queue, image.buffer());
    assert_eq!(pixels.len(), (bounds.width * bounds.height) as usize);
    pixels
}

struct Ramp;

impl Source for Ramp {
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("vectorscope ramp"))
    }

    fn domain(&self) -> Domain {
        let mut grid = Grid::axis_aligned([0.; 2], [1.; 2]);
        grid.coverage = 8;
        Domain {
            bounds: Some(CellRegion::new([0, 0], [320, 192])),
            grid,
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, EvaluationError> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| {
                    let flag = if x < 36 { 0. } else { 8. };
                    match y {
                        // The first two bands leave the plot at HDR and SDR zoom, respectively.
                        0..24 => [0., 0., 8., flag],
                        24..36 => [0., 0., 1., flag],
                        _ => [x as f32 / 250., y as f32 / 201., 0.37, flag],
                    }
                })
            })
            .collect())
    }
}

#[test]
fn vector_density_tracks_the_capped_mapped_population_and_bin_counts() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let input = evaluation::source(Arc::new(Ramp));
    let image = context.request_full(input.clone()).unwrap();
    let pixels = pollster::block_on(context.request_images(&queue, vec![image]))
        .unwrap()
        .pop()
        .unwrap();
    let visible = [1920, 1280];
    let samples = [1024, 683];
    let rotated = TextureMapping {
        origin: [0.07, 0.94],
        x_axis: [-0.12, -0.91],
        y_axis: [0.98, 0.14],
    };
    let uncovered = TextureMapping::from([0., 0., 0.1, 1.]);
    let display = |target, amplification| Accumulation::DisplayVector {
        target,
        amplification,
    };
    let scene = |amplification| Accumulation::SceneVector { amplification };
    for (accumulation, mapping) in [
        (display(OutputTarget::Srgb, 1), TextureMapping::IDENTITY),
        (display(OutputTarget::Srgb, 1), rotated),
        (display(OutputTarget::Srgb, 2), rotated),
        (display(OutputTarget::DisplayP3, 4), rotated),
        (display(OutputTarget::Rec2020_1000, 8), rotated),
        (display(OutputTarget::Srgb, 1), uncovered),
        (scene(1), TextureMapping::IDENTITY),
        (scene(8), rotated),
        (scene(1), uncovered),
    ] {
        let gain = accumulation.amplification();
        let capped = trace(input.clone(), samples, mapping, accumulation).unwrap();
        let trace = trace(input.clone(), visible, mapping, accumulation).unwrap();
        assert!(trace.same_definition(&capped));
        let [bins, totals] = testing::histogram(&context, &queue, &capped, pixels.buffer());
        let total = totals[0];
        if mapping == uncovered {
            // Entirely within the uncovered left edge.
            assert_eq!(total, 0);
        } else {
            assert!(total > 0 && total < samples[0] * samples[1]);
            assert!(bins.iter().filter(|&&b| b > 0).count() > 100);
        }
        if mapping == TextureMapping::IDENTITY {
            // Centre sampling excludes 115 columns at the left. Both blue bands
            // have a negative Bradford response. The whole ramp is scene-valid.
            if accumulation == scene(1) {
                assert_eq!(total, (683 - 128) * (1024 - 115));
            } else {
                // In sRGB the top 85 rows and 221 ramp columns exceed peak.
                assert_eq!(total, (128 - 85) * (1024 - 115) + (683 - 128) * (803 - 115));
            }
        }
        if gain > 1 {
            assert!(bins.iter().sum::<u32>() < total);
        }

        let actual = evaluate(&device, &queue, &context, trace);
        for (i, rgba) in actual.iter().enumerate() {
            let share = bins[i] as f32 / total.max(1) as f32;
            let density = share * 10000. * (gain * gain) as f32;
            let intensity = ((1. + density).log2() * 0.18).min(1.);
            // The density is independent of the representative bin colour.
            assert!(
                (rgba[3] - intensity).abs() < 1e-6,
                "{accumulation:?} bin {i}: {rgba:?} vs {intensity}"
            );
            assert!(rgba.iter().all(|v| v.is_finite()));
            if bins[i] == 0 {
                assert_eq!(*rgba, [0.; 4]);
            }
        }
    }
}

#[test]
fn waveform_mode_and_vector_zoom_are_independent() {
    let input = evaluation::source(Arc::new(Ramp));
    let measure = |plot, amplification, target| {
        trace(
            input.clone(),
            [320, 192],
            TextureMapping::IDENTITY,
            Settings {
                plot,
                amplification,
                target,
            }
            .into(),
        )
    };
    let srgb = OutputTarget::Srgb;
    let hdr = OutputTarget::Rec2020_1000;
    let rgb = measure(Plot::Rgb, 1, srgb).unwrap();
    let luma = measure(Plot::Luma, 8, srgb).unwrap();
    let vector = measure(Plot::Vector, 1, srgb).unwrap();
    let scene = measure(Plot::SceneVector, 1, srgb).unwrap();
    let balance = measure(Plot::Balance, 1, srgb).unwrap();
    assert!(rgb.same_definition(&luma));
    assert!(rgb.identity().is_some());
    assert!(!rgb.same_definition(&vector));
    assert!(!vector.same_definition(&scene));
    assert!(!balance.same_definition(&scene));
    assert!(balance.same_definition(&measure(Plot::Balance, 8, hdr).unwrap()));
    assert_eq!(Accumulation::Balance.endpoint(), PreviewEndpoint::Graded);
    assert!(!vector.same_definition(&measure(Plot::Vector, 1, hdr).unwrap()));
    assert!(scene.same_definition(&measure(Plot::SceneVector, 1, hdr).unwrap()));
    for (plot, original) in [(Plot::Vector, vector), (Plot::SceneVector, scene)] {
        assert!(!original.same_definition(&measure(plot, 8, srgb).unwrap()));
        assert!(measure(plot, 3, srgb).is_err());
    }
}

struct Primaries;

impl Source for Primaries {
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("waveform primaries"))
    }

    fn domain(&self) -> Domain {
        let mut grid = Grid::axis_aligned([0.; 2], [1.; 2]);
        grid.coverage = 8;
        Domain {
            bounds: Some(CellRegion::new([0, 0], [2, 128])),
            grid,
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, EvaluationError> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right()).map(move |x| match (x, y) {
                    (0, 0) => [1., 0., 0., 8.],
                    (1, 0) => [0., 0., 1., 8.],
                    (1, 1) => [0., 0.18, 0., 8.],
                    (1, 64..96) => [2., 0., 0., 8.],
                    (1, 96..) => [0., 1., 0., 0.],
                    _ => [0., 0., 0., 8.],
                })
            })
            .collect())
    }
}

#[test]
fn waveform_normalizes_rgb_and_luma_per_visible_column() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let visible = [2, 128];
    let mapping = TextureMapping {
        origin: [1., 0.],
        x_axis: [-1., 0.],
        y_axis: [0., 1.],
    };
    let settings = Settings {
        target: OutputTarget::Srgb,
        plot: Plot::Luma,
        amplification: 1,
    };
    let input = evaluation::source(Arc::new(Primaries));
    let trace = trace(input, visible, mapping, settings.into()).unwrap();
    let actual = evaluate(&device, &queue, &context, trace);
    let (counts, colours) = actual.split_at(PLANE_LEN);
    let at = |x, y| counts[y * BINS as usize + x];
    // Mirroring puts blue on the left. Only 64 samples there are covered
    // and within range. sRGB luma is 7.22% for blue and 21.26% for red.
    for (x, channel, luma_row, total) in [(64, 2, 237, 64.), (192, 0, 201, 128.)] {
        let one = (1_f32 + 1000. / total).log2() * 0.18;
        assert!((at(x, 0)[channel] - one).abs() < 1e-6);
        assert!((at(x, luma_row)[3] - one).abs() < 1e-6);
        assert_eq!(at(x, 255), [1.; 4]);
    }
    // Linear 18% green encodes to 46.14% with 32.99% luma.
    assert_eq!(at(64, 137)[1], at(64, 0)[2]);
    assert_eq!(at(64, 171)[3], at(64, 0)[2]);
    assert_eq!(counts.iter().flatten().filter(|&&d| d > 0.).count(), 14);
    for (density, tint) in counts.iter().zip(colours) {
        assert_eq!(density[3], tint[3]);
    }
    assert_eq!(colours[237 * 256 + 64][..3], [0., 0., 1.]);
    assert_eq!(colours[201 * 256 + 192][..3], [1., 0., 0.]);
}

#[test]
fn a_plot_window_still_counts_the_entire_population() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let image = evaluation::source(Arc::new(Ramp));
    let root = trace(
        image,
        [320, 192],
        TextureMapping::IDENTITY,
        Accumulation::DisplayVector {
            target: OutputTarget::Srgb,
            amplification: 1,
        },
    )
    .unwrap();
    let plot = root.domain().finite().unwrap();
    let read = |bounds: CellRegion| {
        let request = context
            .request(
                root.clone(),
                Region {
                    bounds,
                    grid: root.domain().grid,
                },
                Tiling { tile: [64, 64] },
            )
            .unwrap();
        let mut values = vec![[0.; 4]; (bounds.width * bounds.height) as usize];
        context
            .read(
                &queue,
                &request,
                || false,
                |block, pixels| {
                    for (y, row) in pixels.chunks_exact(block.width as usize).enumerate() {
                        let start = bounds.index([block.x, block.y + y as i32]);
                        values[start..start + row.len()].copy_from_slice(row);
                    }
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        values
    };

    // Request the window first so a cached full trace cannot satisfy it.
    let window = CellRegion::new([99, 99], [53, 47]);
    let part = read(window);
    let full = read(plot);
    assert!(part.iter().any(|pixel| pixel[3] > 0.));
    for (y, row) in part.chunks_exact(window.width as usize).enumerate() {
        let start = plot.index([window.x, window.y + y as i32]);
        assert_eq!(row, &full[start..start + row.len()]);
    }
}
