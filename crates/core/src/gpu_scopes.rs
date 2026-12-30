//! One global reduction in plot coordinates for each display instrument.
use crate::{
    Error,
    evaluation::{
        Binding, CellRegion, Domain, Error as EvaluationError, Fragment, Grid, Operation,
        PlannedImage, Read, Resource, RetainedKey, Shared, Storage, Tiling, Value, Work, WorkUnits,
        aligned_units,
        value::{self, Access, Calculation, GpuRasterKernel},
    },
    geometry::TextureMapping,
    rendering::preview::DisplayTexture,
    scopes::{BINS, Basis, PLANE_LEN, Plot, Settings},
};
use std::{
    hash::{Hash, Hasher},
    sync::{Arc, Weak},
};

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
    let source = Input::Raster(image.domain().finite()?);
    let trace = Trace::new(source, visible, mapping, settings)?;
    Ok(Value::from_operation(domain(), [image], trace))
}

/// Measure an already submitted target-linear reference without a photographic
/// value. The texture must remain immutable and belong to the evaluator's device.
/// Mapping and trace channels follow [`display_trace`].
pub fn texture_trace(
    image: &Arc<DisplayTexture>,
    visible: [u32; 2],
    mapping: TextureMapping,
    settings: Settings,
) -> Result<Value, Error> {
    if image.target() != settings.target {
        return Err(Error::InvalidParameter(
            "scope target differs from reference",
        ));
    }
    let trace = Trace::new(Input::Reference(image.clone()), visible, mapping, settings)?;
    Ok(Value::from_operation(domain(), [], trace))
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

#[derive(Clone)]
enum Input {
    Raster(CellRegion),
    Reference(Arc<DisplayTexture>),
}

// A retained trace can identify its immutable reference without pinning its pixels.
#[derive(Debug)]
struct ReferenceIdentity(Weak<DisplayTexture>);

impl PartialEq for ReferenceIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }
}

impl Hash for ReferenceIdentity {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.as_ptr().hash(state);
    }
}

#[derive(Clone)]
struct Trace {
    source: Input,
    samples: [u32; 2],
    mapping: TextureMapping,
    settings: Settings,
}

impl Trace {
    fn new(
        source: Input,
        visible: [u32; 2],
        mapping: TextureMapping,
        settings: Settings,
    ) -> Result<Self, Error> {
        let samples = sample_size(visible);
        let settings = accumulation_settings(settings.validate(samples)?);
        if [mapping.origin, mapping.x_axis, mapping.y_axis]
            .into_iter()
            .flatten()
            .any(|v| !v.is_finite())
        {
            return Err(Error::InvalidParameter("nonfinite scope mapping"));
        }
        Ok(Self {
            source,
            samples,
            mapping,
            settings,
        })
    }
}

impl Operation for Trace {
    fn key(&self) -> Option<RetainedKey> {
        let reference = match &self.source {
            Input::Raster(_) => None,
            Input::Reference(texture) => Some(ReferenceIdentity(Arc::downgrade(texture))),
        };
        let map = self.mapping;
        Some(RetainedKey::new((
            "display trace",
            reference,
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
        Ok(match self.source {
            Input::Raster(region) => vec![Read::new(0, region)],
            Input::Reference(_) => vec![],
        })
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
        let reads = self.reads(out)?.into_iter().map(|read| {
            inputs[read.input]
                .request(read.region)
                .map(Calculation::input)
        });
        Calculation::new(
            domain,
            out,
            reads.collect::<Result<_, _>>()?,
            value::Operation::gpu_raster((*self).clone()),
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
        self.encode(fragment, inputs, output).map(|_| ())
    }
}

impl Trace {
    fn encode(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<[Resource; 2], EvaluationError> {
        let (code, mut bindings) = match (&self.source, inputs) {
            (Input::Raster(_), [image]) => {
                let layout = fragment.uniform(&[
                    image.region.width,
                    image.region.height,
                    image.domain.grid.coverage,
                    0,
                ]);
                (
                    concat!(
                        include_str!("rendering/attachment_pixel.wgsl"),
                        include_str!("gpu_scopes/buffer.wgsl"),
                        include_str!("gpu_scopes/trace.wgsl"),
                    ),
                    vec![(0, Binding::Read(image.resource)), (4, layout)],
                )
            }
            (Input::Reference(texture), []) => {
                let view = texture.linear.create_view(&Default::default());
                (
                    concat!(
                        include_str!("gpu_scopes/texture.wgsl"),
                        include_str!("gpu_scopes/trace.wgsl")
                    ),
                    vec![(0, Binding::Shared(Shared::Texture(view)))],
                )
            }
            _ => return Err(EvaluationError::InvalidParameter("unexpected scope inputs")),
        };
        let code: Arc<str> = code.into();
        let parameters =
            fragment.uniform(&Parameters::new(self.samples, self.mapping, self.settings));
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

        bindings.extend([
            (1, parameters.clone()),
            (2, Binding::Write(bins)),
            (3, Binding::Write(total)),
        ]);
        let [w, h] = self.samples;
        fragment.work.push(Work::Compute {
            code: code.clone(),
            entry: "reduce",
            bindings,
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
                (5, Binding::Write(output.resource)),
            ],
            PLANE_LEN as u32,
        );
        Ok([bins, total])
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Parameters {
    size: [u32; 4],
    luma_gain: [f32; 4],
    direction_extent: [f32; 4],
    uv_x: [f32; 4],
    uv_y: [f32; 4],
}

impl Parameters {
    fn new(size: [u32; 2], mapping: TextureMapping, settings: Settings) -> Self {
        let basis = Basis::new(settings.target);
        Self {
            size: [
                size[0],
                size[1],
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
