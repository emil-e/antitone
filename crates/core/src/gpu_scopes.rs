//! One global reduction in plot coordinates for each display instrument.
use crate::{
    Error,
    evaluation::{
        Binding, CellRegion, Domain, Error as EvaluationError, Fragment, Grid, Operation,
        PlannedImage, Read, Resource, RetainedKey, Storage, Tiling, Value, Work, WorkUnits,
        aligned_units,
        value::{self, Access, Calculation, GpuRasterKernel},
    },
    geometry::TextureMapping,
    scopes::{BINS, Basis, PLANE_LEN, Plot, Settings},
};
use std::sync::Arc;

/// Measure a target-linear photographic value on the visible pixel grid, capped
/// at 1024 samples on the longest side. The affine mapping takes normalized
/// viewport coordinates to normalized coordinates in the finite input raster.
///
/// The 256×256 trace contains either opaque vectorscope colours or four waveform
/// densities (R, G, B, luma). Switching waveform channels is a presentation choice.
pub fn display_trace(
    image: Value,
    visible: [u32; 2],
    mapping: TextureMapping,
    settings: Settings,
) -> Result<Value, Error> {
    let source = image.domain().finite()?;
    let samples = sample_size(visible);
    let settings = accumulation_settings(settings.validate(samples)?);
    if [mapping.origin, mapping.x_axis, mapping.y_axis]
        .into_iter()
        .flatten()
        .any(|v| !v.is_finite())
    {
        return Err(Error::InvalidParameter("nonfinite scope mapping"));
    }
    let trace = Trace {
        source,
        samples,
        mapping,
        settings,
    };
    Ok(Value::from_operation(domain(), [image], trace))
}

/// RGB and luma share the four waveform channels.
pub fn accumulation_settings(mut settings: Settings) -> Settings {
    if settings.plot != Plot::Vector {
        settings.amplification = 1;
        settings.plot = Plot::Rgb;
    }
    settings
}

fn sample_size(visible: [u32; 2]) -> [u32; 2] {
    let scale = (f64::from(visible[0].max(visible[1])) / 1024.).max(1.);
    visible.map(|v| (f64::from(v) / scale).ceil() as u32)
}

fn domain() -> Domain {
    Domain {
        bounds: Some(plot()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    }
}

fn plot() -> CellRegion {
    CellRegion::new([0, 0], [BINS; 2])
}

#[derive(Clone, Copy)]
struct Trace {
    source: CellRegion,
    samples: [u32; 2],
    mapping: TextureMapping,
    settings: Settings,
}

impl Operation for Trace {
    fn key(&self) -> Option<RetainedKey> {
        let map = self.mapping;
        Some(RetainedKey::new((
            "display trace",
            self.settings.target,
            (self.settings.plot == Plot::Vector).then_some(self.settings.amplification),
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

impl GpuRasterKernel for Trace {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), EvaluationError> {
        let [image] = inputs else {
            return Err(EvaluationError::InvalidParameter(
                "expected one scope input",
            ));
        };
        self.encode(fragment, *image, output);
        Ok(())
    }
}

impl Trace {
    fn encode(
        &self,
        fragment: &mut Fragment,
        image: PlannedImage,
        output: PlannedImage,
    ) -> [Resource; 2] {
        let code: Arc<str> = concat!(
            include_str!("rendering/attachment_pixel.wgsl"),
            include_str!("gpu_scopes/trace.wgsl"),
        )
        .into();
        let parameters = fragment.uniform(&Parameters::new(image, *self));
        let (planes, totals) = match self.settings.plot {
            Plot::Vector => (1, 1),
            Plot::Rgb | Plot::Luma => (4, BINS + 1),
        };
        let count = planes * PLANE_LEN as u32;
        let bins = fragment.resource(Storage::Buffer(u64::from(count) * 4));
        let total = fragment.resource(Storage::Buffer(u64::from(totals) * 4));
        fragment.compute(
            code.clone(),
            "clear",
            vec![(2, Binding::Write(bins)), (3, Binding::Write(total))],
            count,
        );

        let [w, h] = self.samples;
        fragment.work.push(Work::Compute {
            code: code.clone(),
            entry: "reduce",
            bindings: vec![
                (0, Binding::Read(image.resource)),
                (1, parameters.clone()),
                (2, Binding::Write(bins)),
                (3, Binding::Write(total)),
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
                (2, Binding::Write(bins)),
                (3, Binding::Write(total)),
                (4, Binding::Write(output.resource)),
            ],
            PLANE_LEN as u32,
        );
        [bins, total]
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Parameters {
    source: [u32; 4],
    size: [u32; 4],
    luma_gain: [f32; 4],
    direction_extent: [f32; 4],
    uv_x: [f32; 4],
    uv_y: [f32; 4],
}

impl Parameters {
    fn new(image: PlannedImage, trace: Trace) -> Self {
        let Trace {
            samples,
            mapping,
            settings,
            ..
        } = trace;
        let basis = Basis::new(settings.target);
        Self {
            source: [
                image.region.width,
                image.region.height,
                image.domain.grid.coverage,
                0,
            ],
            size: [
                samples[0],
                samples[1],
                match settings.plot {
                    Plot::Rgb => 0,
                    Plot::Luma => 1,
                    Plot::Vector => 2,
                },
                settings.target.peak_nits(),
            ],
            luma_gain: [
                basis.luma.x as f32,
                basis.luma.y as f32,
                basis.luma.z as f32,
                settings.amplification as f32,
            ],
            direction_extent: [
                basis.blue_direction.x as f32,
                basis.blue_direction.y as f32,
                (basis.extent / settings.amplification as f64) as f32,
                0.,
            ],
            uv_x: [
                mapping.origin[0],
                mapping.origin[1],
                mapping.x_axis[0],
                mapping.x_axis[1],
            ],
            uv_y: [mapping.y_axis[0], mapping.y_axis[1], 0., 0.],
        }
    }
}

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
