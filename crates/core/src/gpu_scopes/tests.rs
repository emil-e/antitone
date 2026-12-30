use super::*;
use crate::{
    evaluation::{self, Context, Region, Source},
    gpu::submission::Queue,
    gpu_scopes::testing::read_words,
    rendering::OutputTarget,
};

fn evaluate(
    device: &wgpu::Device,
    queue: &Queue,
    context: &Context,
    trace: Value,
) -> Vec<[f32; 4]> {
    let grid = trace.domain().grid;
    let request = context
        .request(
            trace,
            Region {
                bounds: plot(),
                grid,
            },
            Tiling { tile: [128; 2] },
        )
        .unwrap();
    let image = pollster::block_on(context.request_images(queue, vec![request]))
        .unwrap()
        .pop()
        .unwrap();
    let words = read_words(device, queue, image.buffer());
    assert_eq!(words.len(), 4 * PLANE_LEN);
    bytemuck::cast_slice(&words).to_vec()
}

fn upload(queue: &Queue, texture: &wgpu::Texture, pixels: &[[f32; 4]]) {
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(pixels),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture.width() * 16),
            rows_per_image: Some(texture.height()),
        },
        texture.size(),
    );
}

struct Ramp;

impl Source for Ramp {
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("vectorscope ramp"))
    }

    fn domain(&self) -> Domain {
        let mut grid = Grid::axis_aligned([0.; 2], [1.; 2]);
        grid.coverage = 1;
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
fn evaluated_trace_matches_mapped_texture_bins_and_total() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let input = evaluation::source(Arc::new(Ramp));
    let bounds = input.domain().finite().unwrap();
    let mut pixels = Ramp.read(bounds).unwrap();
    for pixel in &mut pixels {
        pixel[3] = if pixel[3] == 8. { 1. } else { 0. };
    }
    let visible = [1920, 1280];
    let samples = [1024, 683];
    let rotated = TextureMapping {
        origin: [0.07, 0.94],
        x_axis: [-0.12, -0.91],
        y_axis: [0.98, 0.14],
    };
    let uncovered = TextureMapping::from([0., 0., 0.1, 1.]);
    for (target, gain, mapping) in [
        (OutputTarget::Srgb, 1, TextureMapping::IDENTITY),
        (OutputTarget::Srgb, 1, rotated),
        (OutputTarget::Srgb, 2, rotated),
        (OutputTarget::DisplayP3, 4, rotated),
        (OutputTarget::Rec2020_1000, 8, rotated),
        (OutputTarget::Srgb, 1, uncovered),
    ] {
        let texture = Arc::new(
            pollster::block_on(DisplayTexture::new(
                &device,
                bounds.width,
                bounds.height,
                target,
            ))
            .unwrap(),
        );
        upload(&queue, &texture.linear, &pixels);
        queue.submit([]);
        let settings = Settings {
            target,
            plot: Plot::Vector,
            amplification: gain,
        };
        let reference = texture_trace(&texture, samples, mapping, settings).unwrap();
        let [bins, totals] = testing::histogram(&context, &queue, reference);
        let total = totals[0];
        if mapping == uncovered {
            // Entirely within the uncovered left edge.
            assert_eq!(total, 0);
        } else {
            assert!(total > 0 && total < samples[0] * samples[1]);
            assert!(bins.iter().filter(|&&b| b > 0).count() > 100);
        }
        if gain > 1 {
            assert!(bins.iter().sum::<u32>() < total);
        }

        let trace = display_trace(input.clone(), visible, mapping, settings).unwrap();
        let actual = evaluate(&device, &queue, &context, trace);
        for (i, rgba) in actual.iter().enumerate() {
            let share = bins[i] as f32 / total.max(1) as f32;
            let density = share * 10000. * (gain * gain) as f32;
            let intensity = ((1. + density).log2() * 0.18).min(1.);
            for (channel, weight) in [0.93, 0.96, 1.].into_iter().enumerate() {
                let expected = (weight * intensity).max(0.025);
                let value = rgba[channel];
                // Float log2 accuracy differs across GPU and host math libraries.
                assert!(
                    (value - expected).abs() < 1e-6,
                    "{target:?} bin {i}: {value} vs {expected}"
                );
            }
            assert_eq!(rgba[3], 1.);
        }
    }
}

#[test]
fn waveform_mode_and_vector_zoom_are_independent() {
    let input = evaluation::source(Arc::new(Ramp));
    let trace = |plot, amplification| {
        display_trace(
            input.clone(),
            [320, 192],
            TextureMapping::IDENTITY,
            Settings {
                plot,
                amplification,
                ..Default::default()
            },
        )
    };
    let rgb = trace(Plot::Rgb, 1).unwrap();
    let luma = trace(Plot::Luma, 8).unwrap();
    let vector = trace(Plot::Vector, 1).unwrap();
    assert!(rgb.same_definition(&luma));
    assert!(rgb.identity().is_some());
    assert!(!rgb.same_definition(&vector));
    assert!(!vector.same_definition(&trace(Plot::Vector, 8).unwrap()));
    assert!(trace(Plot::Vector, 3).is_err());
}

struct Primaries;

impl Source for Primaries {
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("waveform primaries"))
    }

    fn domain(&self) -> Domain {
        let mut grid = Grid::axis_aligned([0.; 2], [1.; 2]);
        grid.coverage = 1;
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
fn waveform_normalizes_rgb_and_luma_per_visible_column_for_both_inputs() {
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
    let mut pixels = Primaries.read(input.domain().finite().unwrap()).unwrap();
    for pixel in &mut pixels {
        pixel[3] /= 8.;
    }
    let reference = Arc::new(
        pollster::block_on(DisplayTexture::new(&device, 2, 128, settings.target)).unwrap(),
    );
    upload(&queue, &reference.linear, &pixels);
    queue.submit([]);
    let texture = texture_trace(&reference, visible, mapping, settings).unwrap();
    drop(reference);

    let raster = display_trace(input, visible, mapping, settings).unwrap();
    for trace in [raster, texture] {
        let actual = evaluate(&device, &queue, &context, trace);
        let at = |x, y| actual[plot().index([x, y])];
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
        assert_eq!(actual.iter().flatten().filter(|&&d| d > 0.).count(), 14);
    }
}

#[test]
fn reference_keys_share_waveform_modes_without_retaining_or_aliasing_images() {
    let (device, _queue) = crate::gpu::test_device();
    let settings = Settings::default();
    let reference = || {
        Arc::new(pollster::block_on(DisplayTexture::new(&device, 1, 1, settings.target)).unwrap())
    };
    let key = |image: &Arc<DisplayTexture>, plot| {
        texture_trace(
            image,
            [1; 2],
            TextureMapping::IDENTITY,
            Settings { plot, ..settings },
        )
        .unwrap()
        .identity()
        .unwrap()
        .clone()
    };
    let image = reference();
    let weak = Arc::downgrade(&image);
    let rgb = key(&image, Plot::Rgb);
    assert_eq!(rgb, key(&image, Plot::Luma));
    drop(image);
    assert!(weak.upgrade().is_none());
    assert_ne!(rgb, key(&reference(), Plot::Rgb));
}

#[test]
fn a_plot_window_still_counts_the_entire_population() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let image = evaluation::source(Arc::new(Ramp));
    let root = display_trace(
        image,
        [320, 192],
        TextureMapping::IDENTITY,
        Settings {
            target: OutputTarget::Srgb,
            plot: Plot::Vector,
            amplification: 1,
        },
    )
    .unwrap();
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
    let full = read(plot());
    assert!(part.iter().any(|pixel| pixel[2] > 0.025));
    for (y, row) in part.chunks_exact(window.width as usize).enumerate() {
        let start = plot().index([window.x, window.y + y as i32]);
        assert_eq!(row, &full[start..start + row.len()]);
    }
}
