//! A display vectorscope is one global reduction in plot coordinates.
use super::{BINS, PLANE_LEN, Parameters, Plot, Settings};
use crate::{
    Error,
    evaluation::{
        Binding, CellRegion, Domain, Error as EvaluationError, Fragment, Grid, Operation,
        PlannedImage, Read, RetainedKey, Storage, Tiling, Value, Work, WorkUnits, aligned_units,
        value::{self, Access, Calculation, GpuRasterKernel},
    },
    geometry::TextureMapping,
    rendering::OutputTarget,
};
use std::sync::Arc;

/// Measure a target-linear photographic value on the visible pixel grid, capped
/// at 1024 samples on the longest side. The affine mapping takes normalized
/// viewport coordinates to normalized coordinates in the finite input raster.
/// The result is a 256×256 trace ready for presentation without colour rendering.
pub fn display_vectorscope(
    image: Value,
    target: OutputTarget,
    visible: [u32; 2],
    mapping: TextureMapping,
    amplification: u32,
) -> Result<Value, Error> {
    let samples = super::sample_size(visible);
    let settings = Settings {
        target,
        plot: Plot::Vector,
        amplification,
    }
    .validate(samples)?;
    if [mapping.origin, mapping.x_axis, mapping.y_axis]
        .into_iter()
        .flatten()
        .any(|v| !v.is_finite())
    {
        return Err(Error::InvalidParameter("nonfinite vectorscope mapping"));
    }
    let source = image.domain().finite()?;
    let domain = Domain {
        bounds: Some(plot()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    Ok(Value::from_operation(
        domain,
        [image],
        Vector {
            source,
            samples,
            mapping,
            settings,
        },
    ))
}

fn plot() -> CellRegion {
    CellRegion::new([0, 0], [BINS; 2])
}

#[derive(Clone, Copy)]
struct Vector {
    source: CellRegion,
    samples: [u32; 2],
    mapping: TextureMapping,
    settings: Settings,
}

impl Operation for Vector {
    fn key(&self) -> Option<RetainedKey> {
        let map = self.mapping;
        Some(RetainedKey::new((
            "display vectorscope",
            self.settings.target,
            self.settings.amplification,
            self.samples,
            [map.origin, map.x_axis, map.y_axis].map(|v| v.map(f32::to_bits)),
        )))
    }

    fn access(&self) -> Access {
        Access::Neighborhood
    }

    fn reads(&self, _: CellRegion) -> Result<Vec<Read>, EvaluationError> {
        Ok(vec![Read::new(0, self.source)])
    }

    fn work_units(&self, out: CellRegion, _: Tiling) -> Result<WorkUnits, EvaluationError> {
        // Every bin depends on the same population, including samples outside the plot.
        aligned_units(plot(), out, [BINS; 2])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        out: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, EvaluationError> {
        Calculation::new(
            domain,
            out,
            vec![Calculation::input(inputs[0].request(self.source)?)],
            value::Operation::gpu_raster(*self),
        )
        .map(Some)
    }
}

impl GpuRasterKernel for Vector {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), EvaluationError> {
        let [image] = inputs else {
            return Err(EvaluationError::InvalidParameter(
                "vectorscope expects one raster",
            ));
        };
        let code: Arc<str> = concat!(
            include_str!("../rendering/attachment_pixel.wgsl"),
            include_str!("density.wgsl"),
            include_str!("reduce.wgsl"),
            include_str!("vector.wgsl"),
        )
        .into();
        let parameters =
            fragment.uniform(&Parameters::new(self.samples, self.mapping, self.settings));
        let layout = fragment.uniform(&[
            image.region.width,
            image.region.height,
            image.domain.grid.coverage,
            0,
        ]);

        let bins = Binding::Write(fragment.resource(Storage::Buffer(PLANE_LEN as u64 * 4)));
        let total = Binding::Write(fragment.resource(Storage::Buffer(4)));
        fragment.compute(
            code.clone(),
            "clear",
            vec![(2, bins.clone()), (3, total.clone())],
            PLANE_LEN as u32,
        );

        let [w, h] = self.samples;
        fragment.work.push(Work::Compute {
            code: code.clone(),
            entry: "reduce",
            bindings: vec![
                (0, Binding::Read(image.resource)),
                (1, parameters.clone()),
                (2, bins.clone()),
                (3, total.clone()),
                (4, layout),
            ],
            groups: [w.div_ceil(16), h.div_ceil(16), 1],
            sampling_work: 1,
            initialize: None,
            unit_output: None,
        });

        fragment.compute(
            code,
            "resolve",
            vec![
                (1, parameters),
                (2, bins),
                (3, total),
                (5, Binding::Write(output.resource)),
            ],
            PLANE_LEN as u32,
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        evaluation::{self, Context, Region, Source},
        gpu_scopes::{GpuScopes, testing::read_words},
        rendering::preview::DisplayTexture,
    };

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
        let scopes = pollster::block_on(GpuScopes::new(&device)).unwrap();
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
            let texture = pollster::block_on(DisplayTexture::new(
                &device,
                bounds.width,
                bounds.height,
                target,
            ))
            .unwrap();
            queue.write_texture(
                texture.linear.as_image_copy(),
                bytemuck::cast_slice(&pixels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bounds.width * 16),
                    rows_per_image: Some(bounds.height),
                },
                texture.linear.size(),
            );
            let settings = Settings {
                target,
                plot: Plot::Vector,
                amplification: gain,
            };
            let mut encoder = device.create_command_encoder(&Default::default());
            scopes
                .encode_mapped(
                    &device,
                    &mut encoder,
                    &texture.linear,
                    samples,
                    mapping,
                    settings,
                )
                .unwrap();
            queue.submit([encoder.finish()]);
            let bins = read_words(&device, &queue, &scopes.bins);
            let total = read_words(&device, &queue, &scopes.totals)[0];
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

            let trace = display_vectorscope(input.clone(), target, visible, mapping, gain).unwrap();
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
            let result = pollster::block_on(context.request_images(&queue, vec![request]))
                .unwrap()
                .pop()
                .unwrap();
            result.submit(&queue, |_| Ok(()), || || {}).unwrap();
            let actual = read_words(&device, &queue, result.buffer());
            assert_eq!(actual.len(), 4 * PLANE_LEN);
            for (i, rgba) in actual.chunks_exact(4).enumerate() {
                let share = bins[i] as f32 / total.max(1) as f32;
                let density = share * 10000. * (gain * gain) as f32;
                let intensity = ((1. + density).log2() * 0.18).min(1.);
                for (channel, weight) in [0.93, 0.96, 1.].into_iter().enumerate() {
                    let expected = (weight * intensity).max(0.025);
                    let value = f32::from_bits(rgba[channel]);
                    // Float log2 accuracy differs across GPU and host math libraries.
                    assert!(
                        (value - expected).abs() < 1e-6,
                        "{target:?} bin {i}: {value} vs {expected}"
                    );
                }
                assert_eq!(f32::from_bits(rgba[3]), 1.);
            }
        }
    }

    #[test]
    fn a_plot_window_still_counts_the_entire_population() {
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, Default::default());
        let image = evaluation::source(Arc::new(Ramp));
        let root = display_vectorscope(
            image,
            OutputTarget::Srgb,
            [320, 192],
            TextureMapping::IDENTITY,
            1,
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
}
