//! One global reduction in plot coordinates for each instrument.
use crate::{
    Error,
    evaluation::{
        Binding, CellRegion, Domain, Error as EvaluationError, Fragment, Grid, Operation,
        PlannedImage, Read, Resource, RetainedKey, Storage, Tiling, Value, Work, WorkUnits,
        aligned_units,
        value::{self, Access, Calculation, GpuRasterKernel},
    },
    geometry::TextureMapping,
    processing::characteristic::MIDDLE_GREY,
    rendering::{OutputTarget, preview::PreviewEndpoint},
    scopes::{
        BALANCE_EV, BALANCE_TINT, BALANCE_WARMTH, BINS, Basis, PLANE_LEN, Plot, SCENE_EXTENT,
        SceneBasis, Settings, validate_raster,
    },
};
use std::sync::Arc;

/// Only choices that affect the reduction. RGB and luma share one waveform;
/// changing display target does not move a scene measurement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Accumulation {
    Waveform(OutputTarget),
    DisplayVector {
        target: OutputTarget,
        amplification: u32,
    },
    SceneVector {
        amplification: u32,
    },
    Balance,
}

impl From<Settings> for Accumulation {
    fn from(settings: Settings) -> Self {
        let Settings {
            plot,
            target,
            amplification,
        } = settings;
        match plot {
            Plot::Rgb | Plot::Luma => Self::Waveform(target),
            Plot::Vector => Self::DisplayVector {
                target,
                amplification,
            },
            Plot::SceneVector => Self::SceneVector { amplification },
            Plot::Balance => Self::Balance,
        }
    }
}

impl Accumulation {
    pub fn endpoint(self) -> PreviewEndpoint {
        match self {
            Self::Waveform(target) | Self::DisplayVector { target, .. } => {
                PreviewEndpoint::Display(target)
            }
            Self::SceneVector { .. } | Self::Balance => PreviewEndpoint::Graded,
        }
    }

    fn plot(self) -> CellRegion {
        let planes = match self {
            Self::Waveform(_) | Self::Balance => 2,
            Self::DisplayVector { .. } | Self::SceneVector { .. } => 1,
        };
        CellRegion::new([0, 0], [BINS, planes * BINS])
    }

    fn amplification(self) -> u32 {
        match self {
            Self::Waveform(_) | Self::Balance => 1,
            Self::DisplayVector { amplification, .. } | Self::SceneVector { amplification } => {
                amplification
            }
        }
    }
}

/// Measure scene-linear AP1 for scene vectors and Balance, target-linear RGB otherwise.
/// The visible pixel grid is capped at 1024 samples on the longest side. The
/// affine mapping takes normalized viewport coordinates to normalized coordinates
/// in the finite input raster.
///
/// Each 256×256 plane holds representative linear RGB and density in alpha.
/// Scene colours are AP1, display colours are relative linear sRGB. Balance
/// stacks Warmth above Tint. The waveform stacks its four density channels
/// (R, G, B, luma) above the corresponding coloured luma plane.
pub fn trace(
    image: Value,
    visible: [u32; 2],
    mapping: TextureMapping,
    accumulation: Accumulation,
) -> Result<Value, Error> {
    let source = image.domain().finite()?;
    let samples = sample_size(visible);
    validate_raster(samples, accumulation.amplification())?;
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
        accumulation,
    };
    let domain = Domain {
        bounds: Some(accumulation.plot()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    Ok(Value::from_operation(domain, [image], trace))
}

fn sample_size(visible: [u32; 2]) -> [u32; 2] {
    let scale = (f64::from(visible[0].max(visible[1])) / 1024.).max(1.);
    visible.map(|v| (f64::from(v) / scale).ceil() as u32)
}

#[derive(Clone, Copy)]
struct Trace {
    source: CellRegion,
    samples: [u32; 2],
    mapping: TextureMapping,
    accumulation: Accumulation,
}

impl Operation for Trace {
    fn key(&self) -> Option<RetainedKey> {
        let map = self.mapping;
        Some(RetainedKey::new((
            "scope trace",
            self.accumulation,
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
        let bounds = self.accumulation.plot();
        aligned_units(bounds, out, [bounds.width, bounds.height])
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
        let (planes, totals) = match self.accumulation {
            // Four waveform counts and three luma colour sums; two Balance
            // counts and the missing opponent coordinate for each row.
            Accumulation::Waveform(_) => (7, BINS + 1),
            Accumulation::Balance => (4, 1),
            Accumulation::DisplayVector { .. } | Accumulation::SceneVector { .. } => (1, 1),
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
#[derive(Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Parameters {
    source: [u32; 4],
    size: [u32; 4],
    luma_gain: [f32; 4],
    direction_extent: [f32; 4],
    uv_x: [f32; 4],
    uv_y: [f32; 4],
    cone_deltas: [[f32; 4]; 2],
    log_axes: [[f32; 2]; 2],
    balance: [f32; 4],
    inverse_axes: [[f32; 2]; 2],
    colour: [[f32; 4]; 3],
}

impl Parameters {
    fn new(image: PlannedImage, trace: Trace) -> Self {
        let Trace {
            samples,
            mapping,
            accumulation,
            ..
        } = trace;
        let gain = accumulation.amplification();
        let mut p = Self {
            source: [
                image.region.width,
                image.region.height,
                image.domain.grid.coverage,
                0,
            ],
            size: [samples[0], samples[1], 0, 0],
            uv_x: [
                mapping.origin[0],
                mapping.origin[1],
                mapping.x_axis[0],
                mapping.x_axis[1],
            ],
            uv_y: [mapping.y_axis[0], mapping.y_axis[1], 0., 0.],
            ..Default::default()
        };
        let colour = match accumulation.endpoint() {
            PreviewEndpoint::Display(target) => {
                let basis = Basis::new(target);
                p.size[2] = u32::from(matches!(accumulation, Accumulation::DisplayVector { .. }));
                p.size[3] = target.peak_nits();
                p.luma_gain = basis.luma.as_vec3().extend(gain as f32).to_array();
                p.direction_extent = [
                    basis.blue_direction.x as f32,
                    basis.blue_direction.y as f32,
                    (basis.extent / f64::from(gain)) as f32,
                    0.,
                ];
                target.linear_to_srgb()
            }
            PreviewEndpoint::Graded => {
                p.balance =
                    [BALANCE_EV, BALANCE_WARMTH, BALANCE_TINT, MIDDLE_GREY].map(|v| v as f32);
                let basis = if accumulation == Accumulation::Balance {
                    p.size[2] = 3;
                    SceneBasis::balance()
                } else {
                    p.size[2] = 2;
                    p.luma_gain[3] = gain as f32;
                    p.direction_extent[2] = (SCENE_EXTENT / f64::from(gain)) as f32;
                    SceneBasis::vectorscope()
                };
                p.cone_deltas = [basis.cones.x_axis, basis.cones.z_axis]
                    .map(|v| v.as_vec3().extend(0.).to_array());
                p.log_axes = basis.log_axes.as_mat2().to_cols_array_2d();
                p.inverse_axes = basis.log_axes.inverse().as_mat2().to_cols_array_2d();
                basis.cones.inverse()
            }
        };
        p.colour = [colour.x_axis, colour.y_axis, colour.z_axis]
            .map(|column| column.as_vec3().extend(0.).to_array());
        p
    }
}

#[cfg(test)]
pub(crate) mod testing;
#[cfg(test)]
mod tests;
